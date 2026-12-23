// 吸收自 docparser-office 0.2.1（MIT OR Apache-2.0，crates.io 存档），见 THIRD_PARTY_NOTICES.md。
// docforge 改动：crate 引用重写（docparser_core→docforge、office 内部→super）。
//! XLSX 解析：ZIP + quick-xml 流式文本提取。
//!
//! 架构：`XlsxRawBackend` -> `ParseCapability`，支持共享字符串表、样式格式化、日期格式。

use std::path::Path;

use chrono::NaiveDate;
use crate::error::{DocError, Result};
use crate::plugin::{ParseCapability, RawComment, RawDoc, RawImage, RawPage};
use quick_xml::events::Event;
use quick_xml::Reader;

use super::merge::MergeCellPolicy;
use super::zip_read_str;

/// XLSX raw 后端。
#[derive(Default)]
pub struct XlsxRawBackend {
    /// 是否读单元格批注（`xl/comments*.xml` / `threadedComments/*`）。默认关：
    /// 批注是附加信息，默认路径不为它多开一次 ZIP 读（对齐 Python `include_regions`）。
    pub include_regions: bool,
    /// 截断阈值（字节，`0` = 关闭）：文件大于它才启用 `truncate_size` 预算
    /// （对齐 Python `policy.truncate_threshold`）。
    pub truncate_threshold: u64,
    /// 截断预算（字符数，`0` = 关闭）：按行累计，超出即停（对齐 Python `truncate_size`）。
    pub truncate_size: usize,
    /// sheet 上限（`0` = 不限）：超出丢弃且**不**置 `truncated`
    /// （对齐 Python `policy.max_sheets`：列表切片后丢弃）。
    pub max_sheets: usize,
    /// 是否提取内嵌位图（对齐 Python `policy.ocr_images`，默认关）：
    /// sheet → drawing → media，只进 `Page.images`（drawing 里没有正文位置）。
    pub ocr_images: bool,
    /// 合并单元格处置（对齐 Python `policy.merge_cell_policy`，默认 `mark`）。
    pub merge_cell_policy: MergeCellPolicy,
}

impl XlsxRawBackend {
    pub fn new(include_regions: bool) -> Self {
        Self {
            include_regions,
            ..Default::default()
        }
    }

    /// 设置截断预算（`0` = 关闭；语义同 Python `_budget`）。
    pub fn with_truncate(mut self, threshold: u64, size: usize) -> Self {
        self.truncate_threshold = threshold;
        self.truncate_size = size;
        self
    }

    /// 设置 sheet 上限（`0` = 不限；语义同 Python `policy.max_sheets`）。
    pub fn with_max_sheets(mut self, max: usize) -> Self {
        self.max_sheets = max;
        self
    }

    /// 设置是否提取内嵌位图（语义同 Python `policy.ocr_images`）。
    pub fn with_ocr_images(mut self, yes: bool) -> Self {
        self.ocr_images = yes;
        self
    }

    /// 设置合并单元格处置（语义同 Python `policy.merge_cell_policy`）。
    pub fn with_merge_cell_policy(mut self, policy: MergeCellPolicy) -> Self {
        self.merge_cell_policy = policy;
        self
    }
}

impl ParseCapability for XlsxRawBackend {
    fn id(&self) -> &str {
        "office-raw"
    }
    fn formats(&self) -> &[&str] {
        &["xlsx"]
    }
    fn parse(&self, path: &Path) -> Result<RawDoc> {
        let mut zip = super::open_zip(path)?;

        // 读取 workbook.xml 获取 sheet 列表
        let wb_xml = zip_read_str(&mut zip, "xl/workbook.xml")?
            .ok_or_else(|| DocError::corrupt("missing xl/workbook.xml"))?;
        let mut sheet_names = parse_sheet_names(&wb_xml)?;
        // sheet 上限：直接丢弃多余 sheet 且**不**置 `truncated`（对齐 Python
        // `sheets = sheets[:max_sheets]`；预算截断才置标志）
        if self.max_sheets > 0 {
            sheet_names.truncate(self.max_sheets);
        }
        // sheet 部件名走 workbook rels（r:id → Target），不要靠 `sheetN.xml` 序号猜：
        // 重命名/重排过的 workbook 用序号会读错表（Python `_read_rels` 同口径）
        let rels = zip_read_str(&mut zip, "xl/_rels/workbook.xml.rels")?
            .map(|x| super::rel_entries(&x))
            .unwrap_or_default();

        // 读取 SharedStrings（惰性）
        let sst = SharedStrings::new(&mut zip)?;

        // 读取 Styles（惰性）
        let styles = Styles::new(&mut zip)?;

        // 截断预算（对齐 Python `_budget`）：文件 > threshold 才启用 size 预算；
        // 预算跨 sheet 累计，命中后当前 sheet 只保留放得下的行，其余 sheet 不再解析
        let budget = super::truncate_budget(path, self.truncate_threshold, self.truncate_size);
        let mut used = 0usize;
        let mut truncated = false;

        // sheet 部件路径先算完：只依赖 workbook rels，不碰 ZIP，便于决定并行策略
        let jobs: Vec<SheetJob> = sheet_names
            .iter()
            .enumerate()
            .map(|(idx, (rid, name))| SheetJob {
                name: name.clone(),
                // rels 命中则用 Target；rel 缺失（手工拼的最小包/损坏包）回退序号命名。
                // 只认 `/worksheet` 关系，`/chartsheet` 等同 r:id 空间里的其它类型不算表。
                part: rels
                    .iter()
                    .find(|(rel_id, rtype, _)| rel_id == rid && rtype.ends_with("/worksheet"))
                    .map(|(_, _, target)| super::resolve_part("xl", target))
                    .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", idx + 1)),
            })
            .collect();

        // 解析每个 sheet。
        //
        // 并行只在不启用截断预算时开：预算的语义是「跨 sheet 累计、命中即停」，
        // 并行会把后面的 sheet 也解析掉——输出虽被丢弃，工作量却白做。
        // 每块各自开一次 ZIP：`ZipArchive` 要 `&mut` 才能读条目，跨线程共享它
        // 只能加锁，等于串行（`sst`/`styles` 是纯数据，只读共享）。
        let mut pages: Vec<RawPage> = Vec::with_capacity(jobs.len());
        if budget == 0 && jobs.len() > 1 {
            let contents = super::parallel::map_chunks_ordered(jobs.clone(), |chunk| {
                let mut z = super::open_zip(path)?;
                chunk
                    .iter()
                    .map(|job| {
                        parse_sheet_content(
                            &mut z,
                            &job.part,
                            &sst,
                            &styles,
                            self.include_regions,
                            self.ocr_images,
                            self.merge_cell_policy,
                        )
                    })
                    .collect()
            })?;
            for (job, content) in jobs.iter().zip(contents) {
                pages.push(sheet_page(
                    &job.name,
                    content,
                    &mut used,
                    budget,
                    &mut truncated,
                ));
            }
        } else {
            for job in &jobs {
                let content = parse_sheet_content(
                    &mut zip,
                    &job.part,
                    &sst,
                    &styles,
                    self.include_regions,
                    self.ocr_images,
                    self.merge_cell_policy,
                )?;
                pages.push(sheet_page(
                    &job.name,
                    content,
                    &mut used,
                    budget,
                    &mut truncated,
                ));
                if truncated {
                    break;
                }
            }
        }

        // 与 Python `if not pages: corrupt("未解析到任何 sheet")` 同判据：
        // 零 sheet 的 workbook 是坏包（sheets 元素空 / 全被 rels 过滤掉），
        // 静默返回空结果会让上游把「空跑」当成解析成功。
        // 注意：**有** sheet 但无数据仍是合法文档（空表块 0 字符），不在此拦。
        if pages.is_empty() {
            return Err(DocError::corrupt("workbook 中没有任何 sheet"));
        }

        Ok(RawDoc {
            pages,
            ..Default::default()
        })
    }
}

/// 一个 sheet 的定位信息（只依赖 workbook rels，不依赖 ZIP 内容）。
#[derive(Clone)]
struct SheetJob {
    name: String,
    part: String,
}

/// 单个 sheet 的解析产物。
///
/// 预算与页面组装**刻意留给调用方**：截断是「跨 sheet 累计」的顺序语义，
/// 只有在一处实现才不会出现两条代码路径各算一套。
struct SheetContent {
    rows: Vec<Vec<String>>,
    meta: SheetMeta,
    comments: Vec<RawComment>,
    images: Vec<RawImage>,
}

/// 回写侧共用的单遍 XLSX 解析产物，避免二次开包读取 workbook/rels/SST/各 sheet XML。
#[cfg(feature = "xlsx")]
pub(crate) struct XlsxWritebackData {
    pub(crate) raw: RawDoc,
    pub(crate) entry_names: Vec<String>,
    pub(crate) wb_xml: String,
    pub(crate) rels_xml: Option<String>,
    pub(crate) ct_xml: Option<String>,
    pub(crate) parts: Vec<String>,
    pub(crate) sheet_names: Vec<String>,
    pub(crate) sheet_xmls: Vec<String>,
    pub(crate) sst_items: Vec<String>,
}

impl XlsxRawBackend {
    /// 单遍解析 XLSX 并保留回写侧所需的原始 XML 与共享字符串表。
    pub(crate) fn parse_for_writeback(&self, path: &Path) -> Result<XlsxWritebackData> {
        let mut zip = super::open_zip(path)?;
        let entry_names: Vec<String> = zip
            .file_names()
            .filter_map(std::result::Result::ok)
            .map(|n| n.into_owned())
            .collect();
        let wb_xml = zip_read_str(&mut zip, "xl/workbook.xml")?
            .ok_or_else(|| DocError::corrupt("missing xl/workbook.xml"))?;
        let mut sheet_pairs = parse_sheet_names(&wb_xml)?;
        if self.max_sheets > 0 {
            sheet_pairs.truncate(self.max_sheets);
        }
        let rels_xml = zip_read_str(&mut zip, "xl/_rels/workbook.xml.rels")?;
        let rels = rels_xml
            .as_deref()
            .map(super::rel_entries)
            .unwrap_or_default();
        let ct_xml = zip_read_str(&mut zip, "[Content_Types].xml")?;
        let sst = SharedStrings::new(&mut zip)?;
        let styles = Styles::new(&mut zip)?;
        let budget = super::truncate_budget(path, self.truncate_threshold, self.truncate_size);
        let mut used = 0usize;
        let mut truncated = false;

        let jobs: Vec<SheetJob> = sheet_pairs
            .iter()
            .enumerate()
            .map(|(idx, (rid, name))| SheetJob {
                name: name.clone(),
                part: rels
                    .iter()
                    .find(|(rel_id, rtype, _)| rel_id == rid && rtype.ends_with("/worksheet"))
                    .map(|(_, _, target)| super::resolve_part("xl", target))
                    .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", idx + 1)),
            })
            .collect();

        let mut pages: Vec<RawPage> = Vec::with_capacity(jobs.len());
        let mut sheet_xmls: Vec<String> = Vec::with_capacity(jobs.len());
        for job in &jobs {
            let xml = zip_read_str(&mut zip, &job.part)?.unwrap_or_default();
            let content = parse_sheet_content_from_xml(
                &mut zip,
                &job.part,
                &xml,
                &sst,
                &styles,
                self.include_regions,
                self.ocr_images,
                self.merge_cell_policy,
            )?;
            sheet_xmls.push(xml);
            pages.push(sheet_page(
                &job.name,
                content,
                &mut used,
                budget,
                &mut truncated,
            ));
            if truncated {
                break;
            }
        }
        if pages.is_empty() {
            return Err(DocError::corrupt("workbook 中没有任何 sheet"));
        }
        let parts = jobs.iter().map(|j| j.part.clone()).collect();
        let sheet_names = jobs.into_iter().map(|j| j.name).collect();
        Ok(XlsxWritebackData {
            raw: RawDoc {
                pages,
                ..Default::default()
            },
            entry_names,
            wb_xml,
            rels_xml,
            ct_xml,
            parts,
            sheet_names,
            sheet_xmls,
            sst_items: sst.items,
        })
    }
}

/// 从已读取的 sheet XML 解析行/列/元信息，并按需读批注/内嵌图。
#[allow(clippy::too_many_arguments)]
fn parse_sheet_content_from_xml(
    zip: &mut zip::ZipArchive<std::fs::File>,
    part: &str,
    xml: &str,
    sst: &SharedStrings,
    styles: &Styles,
    include_regions: bool,
    ocr_images: bool,
    merge_cell_policy: MergeCellPolicy,
) -> Result<SheetContent> {
    let (parsed, mut meta) = parse_sheet_rows_and_meta(xml, sst, styles)?;
    // 合并单元格处置（默认 `mark`：只标注，不改行数据 → 与历史输出逐字节一致）
    let rows = match merge_cell_policy {
        MergeCellPolicy::Mark => parsed.into_iter().map(ParsedRow::into_texts).collect(),
        MergeCellPolicy::Ignore => {
            meta.merges.clear();
            parsed.into_iter().map(ParsedRow::into_texts).collect()
        }
        MergeCellPolicy::Expand => expand_merges(&parsed, &meta.merges),
    };
    let comments = if include_regions {
        sheet_comments(zip, part)
    } else {
        Vec::new()
    };
    // 内嵌图（opt-in）：只进 `Page.images`（drawing 里没有正文位置），
    // 与 Python 一样不受 `structure_mode` 影响
    let images = if ocr_images {
        sheet_images(zip, part)
    } else {
        Vec::new()
    };
    Ok(SheetContent {
        rows,
        meta,
        comments,
        images,
    })
}

/// 读一个 sheet：XML → 行；批注/内嵌图按需再读同部件（顺序与 Python 一致）。
#[allow(clippy::too_many_arguments)]
fn parse_sheet_content(
    zip: &mut zip::ZipArchive<std::fs::File>,
    part: &str,
    sst: &SharedStrings,
    styles: &Styles,
    include_regions: bool,
    ocr_images: bool,
    merge_cell_policy: MergeCellPolicy,
) -> Result<SheetContent> {
    let xml = zip_read_str(zip, part)?.unwrap_or_default();
    parse_sheet_content_from_xml(
        zip,
        part,
        &xml,
        sst,
        styles,
        include_regions,
        ocr_images,
        merge_cell_policy,
    )
}

/// 应用截断预算并组装成页（累计量 `used` / `truncated` 由调用方持有）。
fn sheet_page(
    name: &str,
    content: SheetContent,
    used: &mut usize,
    budget: usize,
    truncated: &mut bool,
) -> RawPage {
    let SheetContent {
        mut rows,
        meta,
        comments,
        images,
    } = content;
    if budget > 0 {
        // 整行放不下就丢该行并停（Python：`used + ln > budget` 触发截断）
        let mut keep = Vec::with_capacity(rows.len());
        for row in rows.drain(..) {
            let cost = row_cost(&row);
            if *used + cost > budget {
                *truncated = true;
                break;
            }
            *used += cost;
            keep.push(row);
        }
        rows = keep;
    }
    // 一个 sheet = 一张表（对齐 Python：空 sheet 仍产出空表块，content 为空）
    let mut item = super::table_item_with_header(rows, meta.header_rows);
    // 与 Python 同形：`merges` 恒存在（可能为空数组），`truncated` 是累计标志
    item.meta.insert("merges".to_string(), meta.merges.into());
    item.meta
        .insert("truncated".to_string(), (*truncated).into());
    RawPage {
        name: Some(name.to_string()),
        items: vec![item],
        comments,
        images,
        ..Default::default()
    }
}

/// 单行在截断预算里的开销：字符数 + 列分隔符（`len-1`）+ 行尾换行 1
/// （逐项对齐 Python `sum(len(c) for c in r) + max(0, len(r) - 1) + 1`）。
fn row_cost(row: &[String]) -> usize {
    let chars: usize = row.iter().map(|c| c.chars().count()).sum();
    chars + row.len().saturating_sub(1) + 1
}

/// 共享字符串表。
struct SharedStrings {
    items: Vec<String>,
}

impl SharedStrings {
    fn new(zip: &mut zip::ZipArchive<std::fs::File>) -> Result<Self> {
        let xml = match zip_read_str(zip, "xl/sharedStrings.xml")? {
            Some(s) => s,
            None => {
                return Ok(SharedStrings { items: Vec::new() });
            }
        };
        let items = parse_sst_items(&xml)?;
        Ok(SharedStrings { items })
    }

    fn get(&self, idx: usize) -> Option<&str> {
        self.items.get(idx).map(|s| s.as_str())
    }
}

/// 解析 `<sst>` 中的 `<si>` 条目。
fn parse_sst_items(xml: &str) -> Result<Vec<String>> {
    let mut reader = Reader::from_str(xml);
    // 不裁剪文本：空白由消费者 trim（实体两侧空格需保留，见 GeneralRef 分支）
    let mut buf = Vec::new();
    let mut items = Vec::new();
    let mut in_t = false;
    let mut text = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().local_name().as_ref() {
                super::tags::SI => {
                    text.clear();
                }
                super::tags::T => {
                    in_t = true;
                }
                _ => {}
            },
            Ok(Event::End(ref e)) => match e.name().local_name().as_ref() {
                super::tags::SI => {
                    items.push(text.trim().to_string());
                    text.clear();
                }
                super::tags::T => {
                    in_t = false;
                }
                super::tags::SST => {
                    break;
                }
                _ => {}
            },
            Ok(Event::Text(ref e)) => {
                if in_t {
                    // quick-xml 0.38+：Text 已是解码后的字符串，实体需显式 unescape
                    let raw = e.xml10_content();
                    if let Ok(t) = quick_xml::escape::unescape(&raw) {
                        text.push_str(&t);
                    }
                }
            }
            Ok(Event::GeneralRef(ref e)) => {
                if in_t {
                    super::push_general_ref(&mut text, e);
                }
            }
            Ok(Event::CData(ref e)) => {
                if in_t {
                    text.push_str(e.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("SST parse error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(items)
}

/// 单元格样式元数据。
#[derive(Default)]
struct Styles {
    num_fmts: std::collections::HashMap<usize, String>,
    xf_num_fmt_ids: Vec<usize>,
}

impl Styles {
    fn new(zip: &mut zip::ZipArchive<std::fs::File>) -> Result<Self> {
        let xml = match zip_read_str(zip, "xl/styles.xml")? {
            Some(s) => s,
            None => return Ok(Styles::default()),
        };
        let mut s = Styles::default();
        s.parse(&xml)?;
        Ok(s)
    }

    fn parse(&mut self, xml: &str) -> Result<()> {
        let mut reader = Reader::from_str(xml);
        // 不裁剪文本：空白由消费者 trim（实体两侧空格需保留，见 GeneralRef 分支）
        let mut buf = Vec::new();
        let mut _in_num_fmts = false;
        let mut _in_cell_xfs = false;
        let mut _num_fmt_id_val: Option<usize> = None;

        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => match e.name().local_name().as_ref() {
                    super::tags::NUM_FMT => {
                        _num_fmt_id_val = None;
                        let mut fmt_id = 0usize;
                        let mut fmt_code = String::new();
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            match attr.key.as_ref() {
                                "numFmtId" => fmt_id = attr.value.parse().unwrap_or(0),
                                "formatCode" => fmt_code = attr.value.to_string(),
                                _ => {}
                            }
                        }
                        if fmt_id >= 164 {
                            self.num_fmts.insert(fmt_id, fmt_code);
                        }
                    }
                    super::tags::XF => {
                        let mut num_fmt_id = 0usize;
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            if attr.key.as_ref() == "numFmtId" {
                                num_fmt_id = attr.value.parse().unwrap_or(0);
                            }
                        }
                        self.xf_num_fmt_ids.push(num_fmt_id);
                    }
                    _ => {}
                },
                Ok(Event::Empty(ref e)) => match e.name().local_name().as_ref() {
                    super::tags::NUM_FMT => {
                        let mut fmt_id = 0usize;
                        let mut fmt_code = String::new();
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            match attr.key.as_ref() {
                                "numFmtId" => fmt_id = attr.value.parse().unwrap_or(0),
                                "formatCode" => fmt_code = attr.value.to_string(),
                                _ => {}
                            }
                        }
                        if fmt_id >= 164 {
                            self.num_fmts.insert(fmt_id, fmt_code);
                        }
                    }
                    super::tags::XF => {
                        let mut num_fmt_id = 0usize;
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            if attr.key.as_ref() == "numFmtId" {
                                num_fmt_id = attr.value.parse().unwrap_or(0);
                            }
                        }
                        self.xf_num_fmt_ids.push(num_fmt_id);
                    }
                    _ => {}
                },
                Ok(Event::End(ref e)) => {
                    if e.name().local_name().as_ref() == super::tags::CELL_XFS {
                        _in_cell_xfs = false;
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => return Err(DocError::corrupt(format!("Styles parse error: {e}"))),
                _ => {}
            }
            buf.clear();
        }
        Ok(())
    }

    /// 判断指定 xf 索引是否为日期格式
    fn is_date_format(&self, xf_idx: Option<usize>) -> bool {
        let num_fmt_id = xf_idx
            .and_then(|i| self.xf_num_fmt_ids.get(i))
            .copied()
            .unwrap_or(0);

        // 内置日期格式 ID: 14-22, 27-36, 45-47, 50-58, 71-81
        matches!(num_fmt_id,
            14..=22 | 27..=36 | 45..=47 | 50..=58 | 71..=81
        ) || self.num_fmts.contains_key(&num_fmt_id)
    }

    /// 获取指定 xf 索引的格式代码字符串（返回 OOXML 格式代码如 "yyyy-mm-dd"）。
    fn code_for(&self, xf_idx: Option<usize>) -> Option<&str> {
        let num_fmt_id = xf_idx
            .and_then(|i| self.xf_num_fmt_ids.get(i))
            .copied()
            .unwrap_or(0);
        if num_fmt_id == 0 {
            return None;
        }
        if let Some(code) = self.num_fmts.get(&num_fmt_id) {
            return Some(code.as_str());
        }
        BUILTIN_FORMATS
            .iter()
            .find(|(id, _)| *id == num_fmt_id)
            .map(|(_, code)| *code)
    }
}

/// OOXML 内置日期格式映射（与 Python ooxml.py BUILTIN_FORMATS 对齐）。
const BUILTIN_FORMATS: &[(usize, &str)] = &[
    (14, "mm-dd-yy"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "m/d/yy h:mm"),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mmss.0"),
];

/// OLE Automation Date 序列号转 NaiveDate。Epoch = Dec 30, 1899。
fn ole_serial_to_date(serial: f64) -> Option<NaiveDate> {
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 30)?;
    let mut days = serial as i64;
    // Lotus 123 bug：serial 60 (Feb 29, 1900) 不存在
    if serial > 0.0 && serial < 60.0 {
        days += 1;
    }
    epoch.checked_add_signed(chrono::Duration::days(days))
}

/// 将 OOXML 日期格式代码转换为 strftime 格式。
fn fmt_to_strftime(fmt: &str) -> String {
    let is_12h = fmt.contains("AM/PM");
    let s = fmt
        .replace("yyyy", "%Y")
        .replace("yy", "%y")
        .replace("mmm", "%b")
        .replace("dd", "%d");
    // 区分分钟 mm 与月份 mm（用占位符避免二次替换，与 Python ooxml.py 一致）
    let s = s.replace(":mm", ":M_M").replace("mm:", "M_M:");
    let s = s
        .replace("mm", "=*=")
        .replace("m", "=*=")
        .replace("=*=", "%m");
    let s = s.replace("M_M", "%M");
    let s = s.replace("ss", "%S").replace("AM/PM", "%p");
    if is_12h {
        s.replace("h", "%I")
    } else {
        s.replace("h", "%H")
    }
}

/// 格式化 Excel 日期（OLE 序列号 + 格式代码 → 字符串）。
fn format_excel_date(serial: f64, format_code: &str) -> String {
    if let Some(date) = ole_serial_to_date(serial) {
        let strfmt = fmt_to_strftime(format_code);
        date.format(&strfmt).to_string()
    } else {
        format!("num:{}", serial)
    }
}

/// 格式化数字：去科学记数法、去前导零，与 Python 的 `str()` 一致。
fn format_number(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(num) = trimmed.parse::<f64>() {
        if num.fract() == 0.0 && num.is_finite() {
            format!("{}", num as i64)
        } else {
            format!("{}", num)
        }
    } else {
        trimmed.to_string()
    }
}

/// 解析 workbook.xml 获取 sheet 名称列表。
fn parse_sheet_names(xml: &str) -> Result<Vec<(String, String)>> {
    let mut reader = Reader::from_str(xml);
    // 不裁剪文本：空白由消费者 trim（实体两侧空格需保留，见 GeneralRef 分支）
    let mut buf = Vec::new();
    let mut sheets = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if e.name().local_name().as_ref() == "sheet" {
                    let mut rid = String::new();
                    let mut name = String::new();
                    for attr in e.attributes().filter_map(|a| a.ok()) {
                        // 属性按完整 QName 比较（`r:id` 与裸 `id` 区分，与迁移前一致）
                        match attr.key.as_ref() {
                            "r:id" => rid = attr.value.to_string(),
                            "name" => name = attr.value.to_string(),
                            // 某些 xlsx 使用短 id 属性
                            "id" if rid.is_empty() => rid = attr.value.to_string(),
                            _ => {}
                        }
                    }
                    if !name.is_empty() {
                        sheets.push((rid, name));
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                if e.name().local_name().as_ref() == "workbook" {
                    break;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("workbook parse error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(sheets)
}

/// sheet 级元信息（对齐 Python `_read_sheet` 返回的 `(merges, frozen)`）。
#[derive(Debug, Default, PartialEq)]
struct SheetMeta {
    /// 前 N 行为表头（0 = 未识别）
    header_rows: usize,
    /// 合并区域（`A1:B2`），保持文档出现顺序
    merges: Vec<String>,
}

/// 一次扫描取 sheet 元信息：冻结窗格 → 表头行，`<mergeCell ref>` → 合并区域。
///
/// 与 Python `_read_sheet` 同判据：只认 `<pane state="frozen" ySplit="N">` 且 `N > 0`，
/// 结果是 1 行表头（不做「冻结 3 行 = 3 行表头」的细分——Python 也只给 1）。
/// 解析失败一律返回空元信息：表头/合并标注是锦上添花，不该把整张表拖成 corrupt
/// （sheet 本身的语法错误由 `parse_sheet_rows` 报）。
#[cfg(test)]
fn parse_sheet_meta(xml: &str) -> SheetMeta {
    let mut meta = SheetMeta::default();
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                match e.name().local_name().as_ref() {
                    "pane" => {
                        let mut state = String::new();
                        let mut y_split = 0i64;
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            match attr.key.as_ref() {
                                "state" => state = attr.value.to_string(),
                                "ySplit" => y_split = attr.value.parse().unwrap_or(0),
                                _ => {}
                            }
                        }
                        if state == "frozen" && y_split > 0 {
                            meta.header_rows = 1;
                        }
                    }
                    "mergeCell" => {
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            if attr.key.as_ref() == "ref" && !attr.value.is_empty() {
                                meta.merges.push(attr.value.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    meta
}

/// 单元格批注：`(单元格引用, 文本)`，按批注部件文档序。
///
/// 优先现代 `threadedComments`（Excel 2019+ 的事实来源，`comments1.xml` 只是兼容镜像）；
/// 两份都读会把同一条批注算两次，故先命中先返回。部件缺失/损坏只丢该 sheet 的批注，
/// 不阻断整表（批注是附加信息）。
fn sheet_comments(zip: &mut zip::ZipArchive<std::fs::File>, sheet_part: &str) -> Vec<RawComment> {
    let Ok(Some(rels)) = zip_read_str(zip, &super::part_rels_path(sheet_part)) else {
        return Vec::new();
    };
    let rels = super::rel_entries(&rels);
    let dir = super::part_dir(sheet_part);

    for (needle, threaded) in [("threadedcomment", true), ("/comments", false)] {
        for (_id, rtype, target) in &rels {
            if !rtype.to_ascii_lowercase().contains(needle) {
                continue;
            }
            let part = super::resolve_part(dir, target);
            let Ok(Some(xml)) = zip_read_str(zip, &part) else {
                continue;
            };
            let got = if threaded {
                threaded_comment_texts(&xml)
            } else {
                legacy_comment_texts(&xml)
            };
            if let Ok(list) = got {
                if !list.is_empty() {
                    return list;
                }
            }
        }
    }
    Vec::new()
}

/// sheet 内嵌图：`sheet → drawing → media`（对齐 Python `_sheet_images`）。
///
/// 与 docx/pptx 的差别只有去重域：这里**不去重**——Python 对每张 drawing 的每个
/// blip 各自产一项，同一 media 被两个 drawing 引用就会出两条（Rust 照抄该口径）。
/// drawing 部件/rels 缺失或损坏只跳过那一块：图片是附加信息，不该拖垮整表。
fn sheet_images(zip: &mut zip::ZipArchive<std::fs::File>, sheet_part: &str) -> Vec<RawImage> {
    let Ok(Some(rels)) = zip_read_str(zip, &super::part_rels_path(sheet_part)) else {
        return Vec::new();
    };
    let mut out: Vec<RawImage> = Vec::new();
    let sheet_dir = super::part_dir(sheet_part);
    for (_id, rtype, target) in super::rel_entries(&rels) {
        if !rtype.to_ascii_lowercase().contains("drawing") {
            continue;
        }
        let drawing = super::resolve_part(sheet_dir, &target);
        let Ok(Some(drawing_xml)) = zip_read_str(zip, &drawing) else {
            continue;
        };
        let drels = zip_read_str(zip, &super::part_rels_path(&drawing))
            .ok()
            .flatten()
            .map(|x| super::rel_entries(&x))
            .unwrap_or_default();
        let drawing_dir = super::part_dir(&drawing);
        for rid in super::image::blip_rids(&drawing_xml) {
            let Some((_, _, media)) = drels.iter().find(|(id, _, _)| *id == rid) else {
                continue;
            };
            let part = super::resolve_part(drawing_dir, media);
            if let Some(im) = super::image::make_image(zip, &part) {
                out.push(im);
            }
        }
    }
    out
}

/// legacy 批注部件（`xl/comments1.xml`）：`<comment ref="A1"><text><r><t>…</t></r></text></comment>`。
///
/// 文本取 `<text>` 下所有 `<t>` 拼接（phonetic `rPh` 不剔除，两侧同口径）；
/// `ref` 为空或文本为空（只有署名/空批注）的条目跳过。
fn legacy_comment_texts(xml: &str) -> Result<Vec<RawComment>> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut out: Vec<RawComment> = Vec::new();
    let mut cell = String::new();
    let mut text = String::new();
    let mut in_comment = false;
    let mut in_t = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                match e.name().local_name().as_ref() {
                    "comment" => {
                        in_comment = true;
                        cell = super::attr_by(e, "ref")
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        text.clear();
                    }
                    "t" => in_t = true,
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => match e.name().local_name().as_ref() {
                "comment" => {
                    in_comment = false;
                    let trimmed = text.trim();
                    if !trimmed.is_empty() && !cell.is_empty() {
                        out.push(RawComment {
                            cell: cell.clone(),
                            text: trimmed.to_string(),
                        });
                    }
                    text.clear();
                }
                "t" => in_t = false,
                _ => {}
            },
            Ok(Event::Text(ref e)) => {
                if in_comment && in_t {
                    if let Ok(t) = quick_xml::escape::unescape(&e.xml10_content()) {
                        text.push_str(&t);
                    }
                }
            }
            Ok(Event::CData(ref e)) => {
                if in_comment && in_t {
                    text.push_str(e.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("XML comment parse error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

/// threaded 批注部件（`xl/threadedComments/threadedComment1.xml`）：
/// `<threadedComment ref="A1" …><text>…</text></threadedComment>`，文本直接取 `<text>` 内字符数据。
fn threaded_comment_texts(xml: &str) -> Result<Vec<RawComment>> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut out: Vec<RawComment> = Vec::new();
    let mut cell = String::new();
    let mut text = String::new();
    let mut in_comment = false;
    let mut in_text = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                match e.name().local_name().as_ref() {
                    "threadedComment" => {
                        in_comment = true;
                        cell = super::attr_by(e, "ref")
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        text.clear();
                    }
                    "text" => in_text = true,
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => match e.name().local_name().as_ref() {
                "threadedComment" => {
                    in_comment = false;
                    let trimmed = text.trim();
                    if !trimmed.is_empty() && !cell.is_empty() {
                        out.push(RawComment {
                            cell: cell.clone(),
                            text: trimmed.to_string(),
                        });
                    }
                    text.clear();
                }
                "text" => in_text = false,
                _ => {}
            },
            Ok(Event::Text(ref e)) => {
                if in_comment && in_text {
                    if let Ok(t) = quick_xml::escape::unescape(&e.xml10_content()) {
                        text.push_str(&t);
                    }
                }
            }
            Ok(Event::CData(ref e)) => {
                if in_comment && in_text {
                    text.push_str(e.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("XML comment parse error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

/// 一行原始数据：`number` 是 0-based **原始行号**，`cells` 是稀疏列（列号 → 文本）。
///
/// 保留行号与列号是 `merge_cell_policy = expand` 的前提：合并区用 `B2:D3`
/// 这种绝对坐标定位，压缩成紧凑数组后位置信息就没了。默认 `mark` 只取
/// [`ParsedRow::texts`]，与历史输出逐字节一致。
struct ParsedRow {
    number: usize,
    /// 按列号升序（`(列号, 文本)`，空单元格不出现）
    cells: Vec<(usize, String)>,
}

impl ParsedRow {
    /// 紧凑文本（消费所有权，避免克隆所有单元格字符串）。
    fn into_texts(self) -> Vec<String> {
        self.cells.into_iter().map(|(_, t)| t).collect()
    }
    /// 紧凑文本（丢空单元格，历史行为，测试用）。
    #[cfg(test)]
    fn texts(&self) -> Vec<String> {
        self.cells.iter().map(|(_, t)| t.clone()).collect()
    }
}

/// `<row r="N">` → 0-based 行号（`N - 1`）；缺 `r` 或解析失败 → `None`。
fn row_number(e: &quick_xml::events::BytesStart<'_>) -> Option<usize> {
    e.attributes()
        .filter_map(|a| a.ok())
        .find(|a| a.key.as_ref() == "r")
        .and_then(|a| a.value.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
}

/// 合并区展开：把左上角文本铺满整个区域，并把行稠密成**按列号对齐**的矩形。
///
/// * 行号用原始 `r=` 序号（空行被跳过但序号不回收），所以 `B2:D3` 能定位到正确的行；
/// * 稠密化是必须的：紧凑数组里「第 2 个值」在不同行对应不同列，铺出来的值会错列；
/// * 每行只裁**尾部**空列，位置语义不变，又不会给每行挂一长串空串（截断预算按行累计）。
/// * 左上角为空（或该行被跳过）就不铺——填空串没有信息增量，还会把空格子变多。
fn expand_merges(rows: &[ParsedRow], merges: &[String]) -> Vec<Vec<String>> {
    use std::collections::BTreeMap;

    let mut dense: Vec<BTreeMap<usize, String>> = rows
        .iter()
        .map(|r| r.cells.iter().cloned().collect())
        .collect();

    for m in merges {
        let Some(((r1, c1), (r2, c2))) = super::merge::parse_merge_ref(m) else {
            continue;
        };
        let Some(top) = rows
            .iter()
            .position(|r| r.number == r1)
            .and_then(|i| dense[i].get(&c1).cloned())
            .filter(|t| !t.trim().is_empty())
        else {
            continue;
        };
        for (i, row) in rows.iter().enumerate() {
            if row.number < r1 || row.number > r2 {
                continue;
            }
            for c in c1..=c2 {
                dense[i].entry(c).or_insert_with(|| top.clone());
            }
        }
    }

    // 全局最大列 + 1：矩形宽度按整个 sheet 算，才能保证列号 ↔ 下标一一对应
    let width = dense
        .iter()
        .flat_map(|m| m.keys().copied())
        .max()
        .map_or(0, |c| c + 1);
    dense
        .into_iter()
        .map(|m| {
            let mut row = vec![String::new(); width];
            for (c, t) in m {
                if let Some(slot) = row.get_mut(c) {
                    *slot = t;
                }
            }
            while row.last().is_some_and(|t| t.is_empty()) {
                row.pop();
            }
            row
        })
        .collect()
}

/// A1 引用列字母 → 0-based 列号（零分配字节扫描）。
fn col_from_ref(r: &str) -> usize {
    let mut col = 0usize;
    for &b in r.as_bytes() {
        if b.is_ascii_alphabetic() {
            col = col * 26 + (b.to_ascii_uppercase() - b'A' + 1) as usize;
        } else {
            break;
        }
    }
    col.saturating_sub(1)
}

/// 单遍解析 sheet 行/列单元格与元信息（冻结窗格 `pane` + `mergeCell`），免二次 XML 扫描。
fn parse_sheet_rows_and_meta(
    xml: &str,
    sst: &SharedStrings,
    styles: &Styles,
) -> Result<(Vec<ParsedRow>, SheetMeta)> {
    let mut reader = Reader::from_str(xml);
    // 不裁剪文本：空白由消费者 trim（实体两侧空格需保留，见 GeneralRef 分支）
    let mut buf = Vec::new();
    let mut rows: Vec<ParsedRow> = Vec::new();
    let mut meta = SheetMeta::default();
    let mut current_row: Vec<(usize, String)> = Vec::new(); // (col_idx, text)
    let mut row_seq = 0usize;
    let mut row_ref: Option<usize> = None;
    let mut cell_col: Option<usize> = None;
    let mut cell_type = 's'; // s = shared string, n = number, b = boolean, e = error, str = inline
    let mut cell_style: Option<usize> = None;
    let mut cell_value = String::new();
    let mut in_v = false;
    let mut in_is = false;
    let mut in_is_t = false;

    let handle_meta = |e: &quick_xml::events::BytesStart<'_>, meta: &mut SheetMeta| {
        match e.name().local_name().as_ref() {
            "pane" => {
                let mut frozen = false;
                let mut y_split = 0i64;
                for attr in e.attributes().filter_map(|a| a.ok()) {
                    match attr.key.as_ref() {
                        "state" => frozen = attr.value.as_ref() == "frozen",
                        "ySplit" => y_split = attr.value.parse().unwrap_or(0),
                        _ => {}
                    }
                }
                if frozen && y_split > 0 {
                    meta.header_rows = 1;
                }
            }
            "mergeCell" => {
                for attr in e.attributes().filter_map(|a| a.ok()) {
                    if attr.key.as_ref() == "ref" && !attr.value.is_empty() {
                        meta.merges.push(attr.value.to_string());
                    }
                }
            }
            _ => {}
        }
    };

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                match e.name().local_name().as_ref() {
                    super::tags::ROW => row_ref = row_number(e),
                    super::tags::C => {
                        cell_type = 's';
                        cell_style = None;
                        cell_value.clear();
                        cell_col = None;
                        for attr in e.attributes().filter_map(|a| a.ok()) {
                            match attr.key.as_ref() {
                                "r" if !attr.value.is_empty() => {
                                    cell_col = Some(col_from_ref(attr.value.as_ref()));
                                }
                                "t" => {
                                    // t: s=shared string, n=number, b=boolean, e=error, str=inlineStr
                                    cell_type = match attr.value.as_ref() {
                                        "s" => 's',                 // shared string
                                        "n" => 'n',                 // number
                                        "b" => 'b',                 // boolean
                                        "e" => 'e',                 // error
                                        "str" | "inlineStr" => 'i', // inline string
                                        _ => 's',
                                    };
                                }
                                "s" => cell_style = attr.value.parse().ok(),
                                _ => {}
                            }
                        }
                    }
                    super::tags::V => {
                        in_v = true;
                    }
                    super::tags::IS => {
                        in_is = true;
                    }
                    super::tags::T if in_is => in_is_t = true,
                    "pane" | "mergeCell" => handle_meta(e, &mut meta),
                    _ => {}
                }
            }
            Ok(Event::End(ref e)) => {
                match e.name().local_name().as_ref() {
                    super::tags::C => {
                        // 处理单元格值
                        let text = match cell_type {
                            's' => {
                                let idx: usize = cell_value.trim().parse().unwrap_or(0);
                                sst.get(idx).unwrap_or("").to_string()
                            }
                            'i' => cell_value.trim().to_string(),
                            'b' => {
                                if cell_value.trim() == "1" {
                                    "True".to_string()
                                } else {
                                    "False".to_string()
                                }
                            }
                            'e' => format!("ERROR:{}", cell_value.trim()),
                            _ => {
                                let val = cell_value.trim();
                                if val.is_empty() {
                                    String::new()
                                } else if styles.is_date_format(cell_style) {
                                    if let Ok(num) = val.parse::<f64>() {
                                        if let Some(code) = styles.code_for(cell_style) {
                                            format_excel_date(num, code)
                                        } else {
                                            format!("num:{}", val)
                                        }
                                    } else {
                                        format!("num:{}", val)
                                    }
                                } else {
                                    format_number(val)
                                }
                            }
                        };

                        let col = cell_col.unwrap_or_else(|| {
                            current_row.last().map_or(0, |(c, _)| c + 1)
                        });
                        current_row.push((col, text));
                        in_v = false;
                        in_is = false;
                        in_is_t = false;
                    }
                    super::tags::ROW => {
                        let number = row_ref.take().unwrap_or(row_seq);
                        row_seq = number.saturating_add(1);
                        current_row.sort_by_key(|(col, _)| *col);
                        if current_row.iter().any(|(_, t)| !t.trim().is_empty()) {
                            rows.push(ParsedRow {
                                number,
                                cells: std::mem::take(&mut current_row),
                            });
                        }
                        current_row.clear();
                    }
                    super::tags::V => {
                        in_v = false;
                    }
                    super::tags::IS => {
                        in_is = false;
                    }
                    super::tags::T if in_is_t => in_is_t = false,
                    _ => {}
                }
            }
            Ok(Event::Empty(ref e)) => match e.name().local_name().as_ref() {
                super::tags::ROW => {
                    if let Some(n) = row_number(e) {
                        row_seq = n.saturating_add(1);
                    }
                }
                "pane" | "mergeCell" => handle_meta(e, &mut meta),
                _ => {}
            },
            Ok(Event::Text(ref e)) => {
                if in_v || in_is_t {
                    let raw = e.xml10_content();
                    if let Ok(t) = quick_xml::escape::unescape(&raw) {
                        cell_value.push_str(&t);
                    }
                }
            }
            Ok(Event::GeneralRef(ref e)) => {
                if in_v || in_is_t {
                    super::push_general_ref(&mut cell_value, e);
                }
            }
            Ok(Event::CData(ref e)) => {
                if in_v || in_is_t {
                    cell_value.push_str(e.as_ref());
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("sheet parse error: {e}"))),
            _ => {}
        }
        buf.clear();
    }

    current_row.sort_by_key(|(col, _)| *col);
    if current_row.iter().any(|(_, t)| !t.trim().is_empty()) {
        let number = row_ref.take().unwrap_or(row_seq);
        rows.push(ParsedRow {
            number,
            cells: current_row,
        });
    }
    Ok((rows, meta))
}

/// 解析 sheet 中的行/列单元格（测试包装）。
#[cfg(test)]
fn parse_sheet_rows(xml: &str, sst: &SharedStrings, styles: &Styles) -> Result<Vec<ParsedRow>> {
    parse_sheet_rows_and_meta(xml, sst, styles).map(|(rows, _)| rows)
}

#[cfg(test)]
#[path = "xlsx_tests.rs"]
mod tests;
