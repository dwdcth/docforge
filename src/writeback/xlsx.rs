// docforge 新增（翻译闭环③写侧）：xlsx 双语回写（补齐表格翻译对 .xlsx 的容器出口）。
//! XLSX 双语回写：解包原 ZIP → 重解析建立权威格单元流 → 逐 sheet 扫描 `<c>` 格位
//! 按文档序配对 → 命中格改写为 inlineStr → 其余部件字节透传，重打包到 `out`。
//!
//! # 对齐口径（与 `backends/office/xlsx.rs` 解析侧逐条镜像）
//!
//! * 单元流：xlsx 的一 sheet = 一页一表（Table 块恒在块序 0），格单元锚点
//!   `p{sheet 名}-b0-r{行}c{列}`（[`crate::emit::to_translation_units`]，格阈值
//!   恒 1 = trim 非空即收；include_regions 默认关 → 页面只有格单元）。回写侧
//!   重解析用同一后端同一默认选项（mark 合并策略 / 不截断 / 不读批注）。
//! * 行列映射（关键镜像点）：解析侧默认 `merge_cell_policy = mark` 不展开合并
//!   区，`TableData.rows` 的行 = sheet XML 里**非全空 `<row>` 的文档序**（行号
//!   取 `r` 属性、缺省按序补位——空行不占行位但序号继续走），列 = 行内 `<c>`
//!   按 `r` 引用列号**升序排稳后的下标**（`<c>` 缺 `r` 引用时列 = 上一格 +1；
//!   自闭合 `<c r="A2"/>` 无内容，解析侧不产格、此处也不占列）。格位扫描按同
//!   一套规则给每个 `<c>` 配 (行, 列) 紧凑下标，即与单元流一一对位——不需要
//!   A1 坐标反解，格元素自带的 `r` 引用就是写回落点。merges 展开格不存在：
//!   mark 策略下合并区只是 `meta["merges"]` 标注，左上角之外的格没有文本就没有
//!   单元没有格位，自然不会误写。
//! * 文本口径（守卫基准）：字符格与解析侧逐字节同口径——t="s"（及 t 缺省，
//!   解析侧默认按共享串解）按 `xl/sharedStrings.xml` 下标解引用（`<si>` 文本
//!   trim，实体 / CDATA 同解），t="inlineStr"/"str" 取 `<is>`/`<v>` 文本 trim。
//!   数值（t="n"）/布尔/错误格此处只留 **XML 原文形态**（如 `<v>45292</v>` 的
//!   `"45292"`）作占位——与解析侧的格式化串（日期 `"01-01-24"`、数字规整）天然
//!   不等，文本守卫自动跳过；且这类格**结构性不可写**（见下），双重防线。
//! * 可写判据：只有字符串格（共享串 / 内联串）写译文——数值/布尔/错误格改写
//!   成文本会把数值格变文本格（对齐、公式引用、SUM 语义全变），宁可漏写也不
//!   错写。文本守卫拦口径漂移，可写判据拦类型误写；格位照常占位保流对齐。
//! * 双保险：每个格位与重解析的对应单元做文本一致性比对，不一致即跳过该格
//!   （单元照常消费保流对齐）——宁漏勿错；`pairs` 里对不上任何单元 id 的
//!   条目一律忽略（不报错），空白译文视同未提供。
//! * ①→④ 源校验：`TranslationPair.source`（① 侧源文本）非 None 时写入前
//!   与当前（④）文本比对，不一致跳过该格并记 `WritebackReport`（函数返回
//!   written / skipped 报告——「宁漏勿错」的可见化）。
//!
//! # 为什么写 inlineStr（而不是改 sharedStrings.xml）
//!
//! 同一共享串常被多格引用（表头跨 sheet、重复值列），改 `<si>` 是全表连锁
//! 改写，译文会串进所有引用格。改为把目标格整体替换成
//! `<c r="…" s="…" t="inlineStr"><is><t>译文</t></is></c>`：影响局部于该
//! `<c>` 元素，同串其他引用格不受扰，`sharedStrings.xml` 字节不动。`r` 引用
//! 与 `s`（样式：字体/边框/自动换行）保留（缺 `r` 的格按行列换算补名），原
//! `t` 与 `<v>`/`<is>`/
//! `<f>` 内容被译文替换——字符串型公式格命中时公式随格消失（译文已固化，
//! 公式重算反而会盖掉译文）。
//!
//! # 三种策略（[`crate::emit::BiStrategy`]）
//!
//! * `BilingualInline`（默认）：格内 `原文\n译文`（同 inlineStr 写回；Excel 需
//!   开启「自动换行」才显示两行，是否补 wrap 样式不强改——改样式超出「定位
//!   改写」的边界）；
//! * `TranslationOnly`：格文本替换为译文；
//! * `OriginalPlusAppendix`：正文格一律不动，追加「译文」sheet（表头行
//!   `单元格 / 原文 / 译文`，数据行 `『sheet 名!A1』 / 原文 / 译文`；sheet 名
//!   按引用规则需要引号时加单引号）。落地 = 新建 worksheet 部件 +
//!   workbook.xml 追 `<sheet>` 声明 + workbook rels 追关系 +
//!   `[Content_Types].xml` 追 override；sheet 名与既有名冲突时依次退让
//!   （`译文`、`译文2`、`译文3`…）；无任何命中译文时整个追加不发生（输出 =
//!   原包透传）。
//!
//! # 覆盖与门控
//!
//! 随 feature `xlsx`（复用解析侧管线，无新依赖）；xlsx 的 .md 出口走
//! [`crate::emit::to_bilingual_markdown`] 纯文本重组，本模块补齐 .xlsx 容器出口。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::backends::office::xlsx::XlsxRawBackend;
use crate::backends::office::{rel_entries, tags, OfficePlugin};
use crate::emit::BiStrategy;
use crate::error::{DocError, Result};
use crate::plugin::FormatPlugin as _;

use super::{Edit, EntryPayload, escape_xml_text, escape_xml_text_into, pair_map, write_entry_payload};

/// 数值/日期/布尔/错误格的跳过原因（可写判据与文本守卫归因共用同一文案）：
/// 这类格写入会把数值格变文本格（对齐 / 公式 / SUM 语义全变），宁漏勿错。
const TYPE_GUARD_SKIP: &str = "数值/日期/布尔/错误格不可写（类型守卫）";

/// xlsx 双语回写：见模块级文档。`pairs` 的 id 与
/// [`crate::emit::to_translation_units`] 同口径（格 `p{sheet}-b{块序}-r{行}c{列}`）；
/// 未匹配 / 空白译文条目忽略；`pair.source` 携带①侧源文本时写入前校验，
/// 不一致跳过并记报告（见 [`crate::emit::TranslationPair`]）；失败返回 `corrupt`。
pub fn writeback_xlsx(
    in_path: impl AsRef<Path>,
    pairs: &[crate::emit::TranslationPair],
    strategy: BiStrategy,
    out: impl AsRef<Path>,
) -> crate::error::Result<crate::writeback::WritebackReport> {
    let in_path = in_path.as_ref();
    let out = out.as_ref();

    // 单遍解析：复用 workbook/rels/content-types/SST/各 sheet XML 与条目名列表，
    // 免二次开包与二次读取/解压全部 sheet XML。
    let wb = XlsxRawBackend::default().parse_for_writeback(in_path)?;
    let doc = OfficePlugin::default().assemble_into(wb.raw);
    let units = crate::emit::to_translation_units(&doc);
    let map = pair_map(pairs);
    let mut report = crate::writeback::WritebackReport::default();

    let entry_names = wb.entry_names;
    let wb_xml = wb.wb_xml;
    let rels_xml = wb.rels_xml;
    let ct_xml = wb.ct_xml;
    let parts = wb.parts;
    let sheet_names = wb.sheet_names;
    let sheet_xmls = wb.sheet_xmls;
    let sst = SharedStrings { items: wb.sst_items };
    let mut slots: Vec<CellSlot> = Vec::new();
    for (idx, xml) in sheet_xmls.iter().enumerate() {
        slots.extend(scan_sheet_slots(xml, idx, &sst)?);
    }

    let matched = matched_translations(&slots, &units, &map, &mut report);

    match strategy {
        BiStrategy::BilingualInline | BiStrategy::TranslationOnly => {
            // BilingualInline = 格内 `原文\n译文`；TranslationOnly = 纯译文。
            // 两者都是整格替换为 inlineStr，只是 `<t>` 内容不同。
            let inline = strategy == BiStrategy::BilingualInline;
            let mut by_sheet: BTreeMap<usize, Vec<Edit>> = BTreeMap::new();
            for (k, tr) in &matched {
                let slot = &slots[*k];
                if !slot.writable {
                    // 数值/日期/布尔/错误格：结构性不可写（见模块头），记报告
                    report.skip(units[*k].id.clone(), TYPE_GUARD_SKIP);
                    continue;
                }
                let cell_xml = if inline {
                    inline_str_cell_pair(slot, units[*k].text.trim(), tr)
                } else {
                    inline_str_cell(slot, tr)
                };
                by_sheet
                    .entry(slot.sheet)
                    .or_default()
                    .push(Edit::Replace(slot.span.0, slot.span.1, cell_xml));
                report.written += 1;
            }
            // sheet 产出 = 原串 + 编辑序列（Spans 流式直写）——第二份 sheet
            // 全量 String 不再拼出。
            let replaced: Vec<(String, EntryPayload<'_>)> = by_sheet
                .into_iter()
                .map(|(idx, edits)| {
                    (parts[idx].clone(), EntryPayload::Spans { original: &sheet_xmls[idx], edits })
                })
                .collect();
            rewrite_zip_with_added(in_path, out, &replaced, &[])?;
            Ok(report)
        }
        BiStrategy::OriginalPlusAppendix => {
            // 附录只收真正写得出译文的格（可写字符串格且文本守卫命中）；
            // 正文格一律原样。
            let rows: Vec<(String, String, String)> = matched
                .iter()
                .filter(|(k, _)| slots[*k].writable)
                .map(|(k, tr)| {
                    let slot = &slots[*k];
                    let name = sheet_names.get(slot.sheet).map_or("", |s| s.as_str());
                    (
                        sheet_cell_ref(name, &slot.a1),
                        units[*k].text.trim().to_string(),
                        (*tr).to_string(),
                    )
                })
                .collect();
            if rows.is_empty() {
                // 无命中译文：输出 = 原包透传（对齐 docx 附录空命中不追加）
                rewrite_zip_with_added(in_path, out, &[], &[])?;
                return Ok(report);
            }
            report.written += rows.len(); // 附录每行 = 一个单元译文的实际写入
            let (replaced, added) =
                build_appendix(&entry_names, &wb_xml, rels_xml.as_deref(), ct_xml.as_deref(), &sheet_names, &rows)?;
            rewrite_zip_with_added(in_path, out, &replaced, &added)?;
            Ok(report)
        }
    }
}

// ---------------------------------------------------------------------------
// 格位扫描（quick-xml 流式，带字节 span；与解析侧 parse_sheet_rows 同序同口径）
// ---------------------------------------------------------------------------

/// 一个候选格位：与格单元流按文档序一一对位。
#[derive(Debug, Clone)]
struct CellSlot {
    /// sheet 序号（workbook 顺序；编辑分发到对应 sheet XML 用）。
    sheet: usize,
    /// `<c …>…</c>` 的字节区间（整个元素；改写即整格替换为 inlineStr）。
    span: (usize, usize),
    /// 原 `s`（样式）属性值——改写保留（字体/边框/自动换行不丢）。
    s_attr: Option<String>,
    /// 与解析侧同口径的格文本（字符格 = SST / 内联串；数值/布尔/错误格 = XML
    /// 原文形态占位——只用于守卫与空白判定，绝不写回）。
    text: String,
    /// 字符串格（t 缺省 / s / inlineStr / str）才可写；数值/布尔/错误格写入会
    /// 把数值格变文本格，宁可跳过（见模块头「可写判据」）。
    writable: bool,
    /// A1 引用（原 `r` 属性或缺 `r` 格按行列换算；附录 sheet 的「单元格」列用）。
    a1: String,
}

/// 扫描中的格累积器（Start `<c>` 到 End `</c>` 之间的属性与文本值）。
struct CellAcc {
    start: usize,
    r_attr: Option<String>,
    s_attr: Option<String>,
    /// 解析侧同款单字母类型：s=共享串（t 缺省同此）、i=内联串、n=数字、
    /// b=布尔、e=错误。
    ty: char,
    value: String,
}

/// 行内已收格（文档序；行收尾时按列号升序排稳）。
struct RawCell {
    col: usize,
    text: String,
    span: (usize, usize),
    r_attr: Option<String>,
    s_attr: Option<String>,
    writable: bool,
}

/// 逐 sheet 扫描候选格位。事件结构与文本口径同解析侧 `parse_sheet_rows`
/// 逐条镜像（含 t 缺省按共享串解、`<c>` 缺 `r` 引用列 = 上一格 +1、自闭合
/// `<c/>` 不产格、全空行不占行位、截断 XML 的末行补收）。
fn scan_sheet_slots(xml: &str, sheet: usize, sst: &SharedStrings) -> Result<Vec<CellSlot>> {
    let mut reader = Reader::from_str(xml);
    // 不裁剪文本：各分支收尾时自行 trim（与解析侧一致，实体两侧空格需保留）
    let mut buf = Vec::new();
    let mut slots: Vec<CellSlot> = Vec::with_capacity(xml.len() / 256);
    let mut row_cells: Vec<RawCell> = Vec::new();
    // 行号：优先 `<row r="N">`，缺 `r` 时按出现顺序补位。空行不产出格位，
    // 但序号必须继续走（合并区 / 稀疏行的行位语义靠它）
    let mut row_seq = 0usize;
    let mut row_ref: Option<usize> = None;
    let mut cell: Option<CellAcc> = None;
    let mut in_v = false;
    let mut in_is = false;
    let mut in_is_t = false;

    loop {
        // quick-xml 0.42 的 buffer_position() 是 u64；本模块 span 统一 usize
        let pos_before = reader.buffer_position() as usize;
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().local_name().as_ref() {
                tags::ROW => row_ref = row_number(e),
                tags::C => {
                    let mut r_attr: Option<String> = None;
                    let mut s_attr: Option<String> = None;
                    let mut ty = 's';
                    for attr in e.attributes().filter_map(|a| a.ok()) {
                        match attr.key.as_ref() {
                            "r" => r_attr = Some(attr.value.to_string()),
                            "t" => {
                                ty = match attr.value.as_ref() {
                                    "s" => 's',
                                    "n" => 'n',
                                    "b" => 'b',
                                    "e" => 'e',
                                    "str" | "inlineStr" => 'i',
                                    _ => 's',
                                };
                            }
                            "s" => s_attr = Some(attr.value.to_string()),
                            _ => {}
                        }
                    }
                    cell = Some(CellAcc {
                        start: pos_before,
                        r_attr,
                        s_attr,
                        ty,
                        value: String::new(),
                    });
                }
                tags::V => in_v = true,
                tags::IS => in_is = true,
                tags::T if in_is => in_is_t = true,
                _ => {}
            },
            Ok(Event::End(ref e)) => match e.name().local_name().as_ref() {
                tags::C => {
                    if let Some(acc) = cell.take() {
                        // `<c>` 缺 `r` 引用时按 Excel 规范「紧跟上一格」定列
                        // （解析侧同款：文档序上一格，不是排序后的）
                        let col = match acc.r_attr.as_deref() {
                            Some(r) if !r.is_empty() => col_from_ref(r),
                            _ => row_cells.last().map_or(0, |c| c.col + 1),
                        };
                        let writable = matches!(acc.ty, 's' | 'i');
                        let text = match acc.ty {
                            's' => {
                                let idx: usize = acc.value.trim().parse().unwrap_or(0);
                                sst.get(idx).unwrap_or("").to_string()
                            }
                            // 内联串与数值/布尔/错误格的 XML 形态：trim 后即文本
                            // （数值格只作占位——解析侧是格式化串，守卫天然不等）
                            _ => acc.value.trim().to_string(),
                        };
                        row_cells.push(RawCell {
                            col,
                            text,
                            span: (acc.start, reader.buffer_position() as usize),
                            r_attr: acc.r_attr,
                            s_attr: acc.s_attr,
                            writable,
                        });
                    }
                    in_v = false;
                    in_is = false;
                    in_is_t = false;
                }
                tags::ROW => {
                    let number = row_ref.take().unwrap_or(row_seq);
                    row_seq = number.saturating_add(1);
                    flush_row(&mut slots, sheet, &mut row_cells, number);
                }
                tags::V => in_v = false,
                tags::IS => in_is = false,
                tags::T if in_is_t => in_is_t = false,
                _ => {}
            },
            Ok(Event::Empty(ref e)) => {
                // `<row r="5"/>`：空行不产出格位，但行序号要跟着走（解析侧同款）；
                // 自闭合 `<c r="A2"/>`：解析侧不产格，此处不占列（镜像）
                if e.name().local_name().as_ref() == tags::ROW {
                    if let Some(n) = row_number(e) {
                        row_seq = n.saturating_add(1);
                    }
                }
            }
            Ok(Event::Text(ref e)) => {
                if in_v || in_is_t {
                    if let Some(acc) = cell.as_mut() {
                        // quick-xml 0.42：无 `&` 时直接追加解码后内容，跳过 unescape 扫描。
                        let content = e.xml10_content();
                        if !content.as_bytes().contains(&b'&') {
                            acc.value.push_str(&content);
                        } else if let Ok(t) = quick_xml::escape::unescape(&content) {
                            acc.value.push_str(&t);
                        }
                    }
                }
            }
            Ok(Event::GeneralRef(ref e)) => {
                if in_v || in_is_t {
                    if let Some(acc) = cell.as_mut() {
                        crate::backends::office::push_general_ref(&mut acc.value, e);
                    }
                }
            }
            Ok(Event::CData(ref e)) => {
                if in_v || in_is_t {
                    if let Some(acc) = cell.as_mut() {
                        acc.value.push_str(e.as_ref());
                    }
                }
            }
            Ok(Event::Eof) => {
                // 收尾：XML 被截断时最后一行可能没有 `</row>`（解析侧同款补一次）
                let number = row_ref.take().unwrap_or(row_seq);
                flush_row(&mut slots, sheet, &mut row_cells, number);
                break;
            }
            Err(e) => return Err(DocError::corrupt(format!("sheet slot scan error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(slots)
}

/// 行收尾：列号升序排稳 → 全空行整体丢弃（不占行位，解析侧同款）→ 非空格发
/// 格位（空文本格不发——与提取侧单元格展开「trim 空即跳过」同口径——但已占
/// 列位，其后格的列下标跳位）。`number` 是该行的 0-based 物理行号（缺 `r` 的
/// 格换算 A1 引用时用）。
fn flush_row(slots: &mut Vec<CellSlot>, sheet: usize, row_cells: &mut Vec<RawCell>, number: usize) {
    row_cells.sort_by_key(|c| c.col);
    if row_cells.iter().any(|c| !c.text.trim().is_empty()) {
        for cell in row_cells.iter() {
            if cell.text.trim().is_empty() {
                continue;
            }
            let a1 = match cell.r_attr.as_deref() {
                Some(r) if !r.is_empty() => r.to_string(),
                _ => format!("{}{}", col_to_ref(cell.col), number + 1),
            };
            slots.push(CellSlot {
                sheet,
                span: cell.span,
                s_attr: cell.s_attr.clone(),
                text: cell.text.clone(),
                writable: cell.writable,
                a1,
            });
        }
    }
    row_cells.clear();
}

/// `<row r="N">` → 0-based 行号（`N - 1`）；缺 `r` 或解析失败 → `None`。
fn row_number(e: &quick_xml::events::BytesStart<'_>) -> Option<usize> {
    e.attributes()
        .filter_map(|a| a.ok())
        .find(|a| a.key.as_ref() == "r")
        .and_then(|a| a.value.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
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

/// 0-based 列号 → A1 列字母（含多字母列：`AA`、`AZ`、`ZZ`…；缺 `r` 引用的格
/// 与附录 sheet 写表头 / 数据行都用它）。
fn col_to_ref(col: usize) -> String {
    let mut n = col;
    let mut bytes = Vec::new();
    loop {
        bytes.push((n % 26) as u8 + b'A');
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    bytes.reverse();
    String::from_utf8(bytes).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 共享字符串表 / workbook sheet 清单（解析侧私有实现的回写侧镜像）
// ---------------------------------------------------------------------------

/// 共享字符串表（`xl/sharedStrings.xml`）：`<si>` 文本 trim、实体 / CDATA 解码，
/// 与解析侧 `SharedStrings` / `parse_sst_items` 同款（私有实现，此处镜像）。
struct SharedStrings {
    items: Vec<String>,
}

impl SharedStrings {
    fn get(&self, idx: usize) -> Option<&str> {
        self.items.get(idx).map(|s| s.as_str())
    }
}

// ---------------------------------------------------------------------------
// 配对与改写
// ---------------------------------------------------------------------------

/// 格位 × 翻译单元按序配对（文本一致性守卫 + ①→④ 源校验）+ 译文查找。
/// 返回 (slot 下标, 译文) 列表，文档序；守卫 / 校验失败**且有译文**的单元
/// 记入 `report.skipped`（无译文是正常未翻译，不是跳过）。
fn matched_translations<'a>(
    slots: &[CellSlot],
    units: &[crate::emit::TranslationUnit],
    map: &HashMap<&str, (&'a str, Option<&str>)>,
    report: &mut crate::writeback::WritebackReport,
) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let n = slots.len().min(units.len());
    for k in 0..n {
        let slot = &slots[k];
        let unit = &units[k];
        // 双保险：格位文本与单元文本必须一致（同一解析器同一文件的确定性
        // 保证）。数值/日期格的格位文本是 XML 原文形态（如 "45292"），与
        // 解析侧格式化串天然不等——按可写性归因：不可写格记类型守卫
        if slot.text.trim() != unit.text.trim() {
            if has_translation(map, &unit.id) {
                let reason = if slot.writable { "文本守卫不一致" } else { TYPE_GUARD_SKIP };
                report.skip(unit.id.clone(), reason);
            }
            continue;
        }
        let Some((tr, src_opt)) = map.get(unit.id.as_str()) else {
            continue;
        };
        let tr = tr.trim();
        if tr.is_empty() {
            continue;
        }
        // ①→④ 边界：译文对携带的①源文本与当前(④)文本不一致 → 跳过并记报告
        //（位置锚点在新文件里指向别的文本，写下去就是静默错位写）
        if let Some(src) = src_opt {
            if src.trim() != unit.text.trim() {
                report.skip(unit.id.clone(), "源文本不一致（提取后文件已变更）");
                continue;
            }
        }
        out.push((k, tr));
    }
    out
}

/// 该单元是否带**非空白译文**：报告的 `skipped` 只收「有译文但没写」——
/// 无译文是正常未翻译，不是跳过（与 `pair_map`「空白译文忽略」同口径）。
fn has_translation(map: &HashMap<&str, (&str, Option<&str>)>, id: &str) -> bool {
    map.get(id).is_some_and(|(tr, _)| !tr.trim().is_empty())
}

/// 目标格整格替换为 inlineStr：`r`（定位，缺 `r` 的格按行列换算补名）与 `s`
/// （样式）保留，`t` 换 `"inlineStr"`、内容换 `<is><t>…</t></is>`——影响局部于
/// 该 `<c>`，同串多引用的其他格与 sharedStrings.xml 均不受扰（见模块头
/// 「为什么写 inlineStr」）。
fn inline_str_cell(slot: &CellSlot, text: &str) -> String {
    let s_extra = slot.s_attr.as_ref().map_or(0, |s| s.len() + 5);
    let mut out = String::with_capacity(slot.a1.len() + s_extra + text.len() + 48);
    out.push_str(r#"<c r=""#);
    out.push_str(&slot.a1);
    out.push('"');
    if let Some(s) = &slot.s_attr {
        out.push_str(r#" s=""#);
        out.push_str(s);
        out.push('"');
    }
    out.push_str(r#" t="inlineStr"><is><t>"#);
    escape_xml_text_into(text, &mut out);
    out.push_str("</t></is></c>");
    out
}

fn inline_str_cell_pair(slot: &CellSlot, orig: &str, tr: &str) -> String {
    let s_extra = slot.s_attr.as_ref().map_or(0, |s| s.len() + 5);
    let mut out = String::with_capacity(slot.a1.len() + s_extra + orig.len() + tr.len() + 50);
    out.push_str(r#"<c r=""#);
    out.push_str(&slot.a1);
    out.push('"');
    if let Some(s) = &slot.s_attr {
        out.push_str(r#" s=""#);
        out.push_str(s);
        out.push('"');
    }
    out.push_str(r#" t="inlineStr"><is><t>"#);
    escape_xml_text_into(orig, &mut out);
    out.push('\n');
    escape_xml_text_into(tr, &mut out);
    out.push_str("</t></is></c>");
    out
}

// ---------------------------------------------------------------------------
// OriginalPlusAppendix：追加「译文」sheet
// ---------------------------------------------------------------------------

/// sheet 名 → `sheet!A1` 引用：按 Excel 公式引用规则，名字含字母/数字/下划线
/// 之外字符、不以字母开头、或形如单元格引用（如 `S1`、`A1`）时加单引号。
fn sheet_cell_ref(name: &str, a1: &str) -> String {
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let first_alpha = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    let letters = name.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    let cell_like = (1..=3).contains(&letters)
        && letters < name.chars().count()
        && name.chars().skip(letters).all(|c| c.is_ascii_digit());
    if plain && first_alpha && !cell_like {
        format!("{name}!{a1}")
    } else {
        format!("'{}'!{a1}", name.replace('\'', "''"))
    }
}

/// 附录 sheet XML：表头行 `单元格 / 原文 / 译文` + 数据行，全部 inlineStr
/// （不引 sharedStrings，与正文改写同一套零副作用口径）。
fn appendix_sheet_xml(rows: &[(String, String, String)]) -> String {
    let mut body = String::from(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>单元格</t></is></c>"#,
    );
    body.push_str(r#"<c r="B1" t="inlineStr"><is><t>原文</t></is></c>"#);
    body.push_str(r#"<c r="C1" t="inlineStr"><is><t>译文</t></is></c></row>"#);
    for (i, (cell, orig, tr)) in rows.iter().enumerate() {
        let r = i + 2;
        body.push_str(&format!(
            concat!(
                r#"<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>{cell}</t></is></c>"#,
                r#"<c r="B{r}" t="inlineStr"><is><t>{orig}</t></is></c>"#,
                r#"<c r="C{r}" t="inlineStr"><is><t>{tr}</t></is></c></row>"#
            ),
            r = r,
            cell = escape_xml_text(cell),
            orig = escape_xml_text(orig),
            tr = escape_xml_text(tr),
        ));
    }
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            "<sheetData>{body}</sheetData></worksheet>"
        ),
        body = body
    )
}

/// 组装「译文」附录：新 worksheet 部件 + workbook 声明 + rels 关系 +
/// `[Content_Types].xml` override。返回 (要替换的部件, 要新增的部件)。
/// 部件名取既有 `xl/worksheets/sheetN.xml` 最大序号 + 1；sheet 名与既有名冲突
/// 时依次退让（`译文`、`译文2`…）；workbook / rels 结构坏到接不上声明时报
/// `corrupt`（宁失败不错包）。
#[allow(clippy::too_many_arguments)]
fn build_appendix(
    entry_names: &[String],
    wb_xml: &str,
    rels_xml: Option<&str>,
    ct_xml: Option<&str>,
    sheet_names: &[String],
    rows: &[(String, String, String)],
) -> Result<(ZipParts, ZipParts)> {
    // sheet 名冲突防御：`译文`、`译文2`、`译文3`… 依次取第一个空位
    let mut name = "译文".to_string();
    let mut n = 1usize;
    while sheet_names.iter().any(|s| s == &name) {
        n += 1;
        name = format!("译文{n}");
    }

    // 新部件名：既有 `xl/worksheets/sheetN.xml` 的最大序号 + 1（只认纯数字
    // 序号部件，撞不上任何既有条目）
    let max_part = entry_names
        .iter()
        .filter_map(|n| {
            n.strip_prefix("xl/worksheets/sheet")
                .and_then(|r| r.strip_suffix(".xml"))
                .and_then(|m| m.parse::<usize>().ok())
        })
        .max()
        .unwrap_or(0);
    let part = format!("xl/worksheets/sheet{}.xml", max_part + 1);
    let part_base = part.rsplit('/').next().unwrap_or(&part).to_string();

    // workbook.xml：`</sheets>` 前插 `<sheet>` 声明（缺 `</sheets>` 退到
    // `</workbook>` 前；两处都没有 = 包坏，报 corrupt）
    let sheet_id = max_attr_usize(wb_xml, "sheet", "sheetId").map_or(1, |m| m + 1);
    let rid = rels_xml
        .map(rel_entries)
        .unwrap_or_default()
        .iter()
        .filter_map(|(id, _, _)| id.strip_prefix("rId").and_then(|v| v.parse::<usize>().ok()))
        .max()
        .map_or(1, |m| m + 1);
    let decl = format!(r#"<sheet name="{name}" sheetId="{sheet_id}" r:id="rId{rid}"/>"#);
    let new_wb = match wb_xml.rfind("</sheets>") {
        Some(p) => insert_at(wb_xml, p, &decl),
        None => match wb_xml.rfind("</workbook>") {
            Some(p) => insert_at(wb_xml, p, &decl),
            None => {
                return Err(DocError::corrupt(
                    "workbook.xml 缺 </sheets>，无法追加附录 sheet",
                ))
            }
        },
    };

    // workbook rels：追加 worksheet 关系；rels 缺失则整件新建（既有 sheet 的
    // 部件解析按 r:id 查不到才回退序号命名，不受新增关系影响）
    let rel = format!(
        concat!(
            r#"<Relationship Id="rId{rid}" "#,
            r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" "#,
            r#"Target="worksheets/{base}"/>"#
        ),
        rid = rid,
        base = part_base
    );
    let mut replaced: ZipParts =
        vec![("xl/workbook.xml".to_string(), EntryPayload::Bytes(new_wb.into_bytes()))];
    let mut added: ZipParts = vec![(
        part.clone(),
        EntryPayload::Bytes(appendix_sheet_xml(rows).into_bytes()),
    )];
    match rels_xml {
        Some(xml) => match xml.rfind("</Relationships>") {
            Some(p) => replaced.push((
                "xl/_rels/workbook.xml.rels".to_string(),
                EntryPayload::Bytes(insert_at(xml, p, &rel).into_bytes()),
            )),
            None => {
                return Err(DocError::corrupt(
                    "workbook rels 缺 </Relationships>，无法追加附录 sheet",
                ))
            }
        },
        None => added.push((
            "xl/_rels/workbook.xml.rels".to_string(),
            EntryPayload::Bytes(
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rel}</Relationships>"#
                )
                .into_bytes(),
            ),
        )),
    }

    // [Content_Types].xml：追加 override；缺失则整件新建，坏到没有 `</Types>`
    // 时不动（结构修复不在回写职责内）
    const SHEET_CT: &str =
        "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
    let override_el = format!(r#"<Override PartName="/{part}" ContentType="{SHEET_CT}"/>"#);
    match ct_xml {
        Some(xml) => {
            if let Some(p) = xml.rfind("</Types>") {
                replaced.push((
                    "[Content_Types].xml".to_string(),
                    EntryPayload::Bytes(insert_at(xml, p, &override_el).into_bytes()),
                ));
            }
        }
        None => added.push((
            "[Content_Types].xml".to_string(),
            EntryPayload::Bytes(
                format!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{override_el}</Types>"#
                )
                .into_bytes(),
            ),
        )),
    }
    Ok((replaced, added))
}

/// 扫 XML 里指定元素的某数字属性最大值（workbook `sheetId` 之类；坏值忽略）。
fn max_attr_usize(xml: &str, elem: &str, attr: &str) -> Option<usize> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut max: Option<usize> = None;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if e.name().local_name().as_ref() == elem {
                    for a in e.attributes().filter_map(|a| a.ok()) {
                        if a.key.as_ref() == attr {
                            if let Ok(v) = a.value.parse::<usize>() {
                                max = Some(max.map_or(v, |m| m.max(v)));
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    max
}

/// 在 `pos` 前插入片段（其余字节原样）。
fn insert_at(xml: &str, pos: usize, piece: &str) -> String {
    let mut out = String::with_capacity(xml.len() + piece.len());
    out.push_str(&xml[..pos]);
    out.push_str(piece);
    out.push_str(&xml[pos..]);
    out
}

// ---------------------------------------------------------------------------
// ZIP 透传重打包（xlsx 专用：带新增条目——「译文」附录 sheet 是新部件。
// 不共用 writeback::zip_util 的 rewrite_zip / rewrite_zip_added：xlsx-only
// 构建不参与那套 cfg 门控，且要保留追加撞名防御、无 mimetype 特判的现状
// 语义；输入 Cursor 与 EntryPayload 载荷直写两处优化同款落地）
// ---------------------------------------------------------------------------

/// 一批 ZIP 部件（条目名 → 载荷）：替换 / 新增清单共用此形。附录部件都是
/// 已拼好的小件（workbook/rels/content-types 的定点插入与新 sheet），恒走
/// [`EntryPayload::Bytes`]；sheet 正文改写走 [`EntryPayload::Spans`]（见
/// [`writeback_xlsx`] 的 inline 路径）。
type ZipParts = Vec<(String, EntryPayload<'static>)>;

/// 输入侧整读内存的上限（字节）：包 ≤ 此值时 `fs::read` 整块读入 +
/// `ZipArchive<Cursor<&[u8]>>`——条目寻址退化为指针运算，消 `BufReader`
/// 缓存失效引发的碎片 lseek 抖动；更大的包回退原文件路径。xlsx 不参与
/// writeback::zip_util 的 cfg 门控（xlsx-only 构建），故本地保一份同值常量
/// 与同款开包逻辑。
const CURSOR_INPUT_MAX: u64 = 64 * 1024 * 1024;

/// 逐条目透传原包字节，`replaced` 中的条目换成新载荷，末尾追加 `added` 新
/// 条目，重打包到 `out`。未被替换命中的条目走 [`zip::ZipWriter::raw_copy_file`]
/// ——原压缩流直拷（不解压不重压，CRC / 时间戳原样），只有命中条目写新
/// 载荷（[`write_entry_payload`]：Bytes 整块 / Spans 切片交替直写）；
/// 输出经同目录临时文件落盘后 rename（原子替换，见 [`super::temp_sibling`]），
/// 中途失败 / ENOSPC 不在目标路径留半残文件。
///
/// 输入侧：包 ≤ 64MB 整读内存走 `Cursor`，否则原文件路径——`ZipArchive`
/// 泛型于 `Read + Seek`，[`repack_xlsx`] 一份条目循环吃两个构造路径。
fn rewrite_zip_with_added(
    in_path: &Path,
    out_path: &Path,
    replaced: &[(String, EntryPayload<'_>)],
    added: &[(String, EntryPayload<'_>)],
) -> Result<()> {
    let len = std::fs::metadata(in_path)
        .map_err(|e| DocError::corrupt(format!("cannot open {}: {e}", in_path.display())))?
        .len();
    if len <= CURSOR_INPUT_MAX {
        let bytes = std::fs::read(in_path)
            .map_err(|e| DocError::corrupt(format!("cannot open {}: {e}", in_path.display())))?;
        let zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..]))
            .map_err(|e| DocError::corrupt(format!("ZIP open failed: {e}")))?;
        repack_xlsx(zip, out_path, replaced, added)
    } else {
        let file = std::fs::File::open(in_path)
            .map_err(|e| DocError::corrupt(format!("cannot open {}: {e}", in_path.display())))?;
        let zip = zip::ZipArchive::new(file)
            .map_err(|e| DocError::corrupt(format!("ZIP open failed: {e}")))?;
        repack_xlsx(zip, out_path, replaced, added)
    }
}

/// 重打包的条目循环（两种输入构造路径共用这一份）：replaced 载荷 / raw copy
/// 透传 / added 载荷 三路。
fn repack_xlsx<R: std::io::Read + std::io::Seek>(
    mut zip: zip::ZipArchive<R>,
    out_path: &Path,
    replaced: &[(String, EntryPayload<'_>)],
    added: &[(String, EntryPayload<'_>)],
) -> Result<()> {
    // 预读条目名即可（目录条目照旧丢弃）：替换条目用 replaced 新载荷、
    // 未触碰条目稍后 raw copy 直拷，均无需旧数据
    let mut entries: Vec<(usize, String)> = Vec::new();
    for i in 0..zip.len() {
        let f = zip
            .by_index(i)
            .map_err(|e| DocError::corrupt(format!("ZIP 读取条目 {i} 失败: {e}")))?;
        if f.is_dir() {
            continue;
        }
        let name = f
            .name()
            .map_err(|e| DocError::corrupt(format!("ZIP 条目 {i} 名字损坏: {e}")))?
            .into_owned();
        entries.push((i, name));
    }
    // 追加条目不得与既有条目撞名（sheetN 由既有序号 +1 推得，理论上不可能）
    for (name, _) in added {
        if entries.iter().any(|(_, n)| n == name) {
            return Err(DocError::corrupt(format!("追加条目 {name} 与既有部件撞名")));
        }
    }

    let tmp = super::temp_sibling(out_path);
    let out_file = std::fs::File::create(&tmp).map_err(|e| {
        DocError::corrupt(format!("cannot create {}: {e}", tmp.display()))
    })?;
    let mut zw = zip::ZipWriter::new(std::io::BufWriter::with_capacity(64 * 1024, out_file));
    // 写入段收进闭包：任一条目写失败直接返回 Err，外层统一删临时件
    //（闭包内 by_index 可变借用 zip，需 FnMut 可变绑定）
    let mut write =
        |zw: &mut zip::ZipWriter<std::io::BufWriter<std::fs::File>>| -> Result<()> {
        let opts = zip::write::SimpleFileOptions::default();
        for (idx, name) in &entries {
            if let Some((_, payload)) = replaced.iter().find(|(n, _)| n == name) {
                zw.start_file(name.as_str(), opts)
                    .map_err(|e| DocError::corrupt(format!("ZIP 写 {name} 失败: {e}")))?;
                write_entry_payload(zw, name, payload)?;
            } else {
                // 未触碰条目：压缩流直拷（不解压不重压）
                let f = zip
                    .by_index(*idx)
                    .map_err(|e| DocError::corrupt(format!("ZIP 读取条目 {idx} 失败: {e}")))?;
                zw.raw_copy_file(f)
                    .map_err(|e| DocError::corrupt(format!("ZIP 写 {name} 失败: {e}")))?;
            }
        }
        for (name, payload) in added {
            zw.start_file(name.as_str(), opts)
                .map_err(|e| DocError::corrupt(format!("ZIP 写 {name} 失败: {e}")))?;
            write_entry_payload(zw, name, payload)?;
        }
        Ok(())
    };
    match write(&mut zw) {
        Ok(()) => match zw.finish() {
            Ok(mut bw) => {
                use std::io::Write as _;
                match bw.flush() {
                    Ok(()) => super::commit_temp(&tmp, out_path),
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp);
                        Err(DocError::corrupt(format!("ZIP 收尾失败: {e}")))
                    }
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(DocError::corrupt(format!("ZIP 收尾失败: {e}")))
            }
        },
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "xlsx_tests.rs"]
mod tests;
