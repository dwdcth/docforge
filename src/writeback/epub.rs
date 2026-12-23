// docforge 新增（翻译闭环①写侧）：EPUB 双语回写。
//! EPUB 双语回写：ZIP 透传 + spine 各 XHTML 重块化对齐 + 定位改写。
//!
//! # 对齐口径（与 `backends/epub.rs` 提取侧逐条对应）
//!
//! * 提取侧管线：`EpubRawBackend`（spine 阅读序：linear="no" / .ncx / 缺件跳过）
//!   → `EpubPlugin::assemble`（每 spine 文档 `parse_blocks` 块化 → 按标题切节；
//!   单节文档坍缩成一段）→ `to_translation_units`。id 的页名来自该 Document
//!   （toc 标题或文档内标题），所以回写侧**重跑同一管线**拿权威 id/文本，
//!   再以同一套块化/切节口径把每个 Document 页映回「spine 文档 × raw 块序」：
//!   - 切节页（多节文档）：页内第 b 块 ↔ 该节的 raw 块下标（标题块被切节
//!     排除，与提取侧一致——这类标题本就不产翻译单元）；
//!   - 坍缩页（单节文档）：单元文本 = 全部非空块文本按 `\n\n` 连接；回写
//!     定位取**全部非空 raw 块**（BilingualInline 插在最后一块之后；
//!     TranslationOnly 首块首文本节点换译文、其余可翻译块的文本节点清空）。
//! * XHTML 定位用与 `plugins/html.rs::parse_blocks` 同口径的扫描（同款触发
//!   顺序 / 空白跳过 / 实体解码），带字节 span。简化取舍：BilingualInline
//!   一律插 `<p class="docforge-tr">`（heading 后也是 p；`</li>` 后插入落在
//!   列表容器内，阅读器容忍）；TranslationOnly 只动可翻译块的文本节点，
//!   Image/Code 结构块原样保留。
//! * 表格格级回写（wave2，与 `writeback::html` 同构，机制详见其模块头
//!   「表格格级回写」）：切节页的 Table 块在表格位逐格消费格单元——扫描的
//!   非空格序列与提取侧格单元同序同数（解析侧无 colspan 展开：td/th 文档序
//!   即列序），逐格配对 + 格文本守卫（不一致跳过该格不写，宁漏勿错）；
//!   TranslationOnly 格内首文本节点换译、其余清空，BilingualInline 格内
//!   `<br class="docforge-tr"/>` 分隔原/译，OriginalPlusAppendix 表格原样
//!   （格译文不进附录）。
//! * **单节坍缩边界**：`EpubPlugin::assemble`（Document 口径）把单节 spine
//!   文档坍缩成一段（`_xhtml_text` 回退同款，表格文本并入段落单元），该形态
//!   不产 Table 块 → 格单元不存在，格替换自动无操作（表格文本仍残留在坍缩
//!   段文本里）；多节（切节）文档表格保留结构块，格替换生效。
//! * 双保险：单元文本与重块化文本一致性比对，不一致跳过该单元（宁漏勿错）；
//!   非 UTF-8 的 spine 条目（罕见，如 GBK 声明件）不做改写（避免改写后
//!   字节与编码声明失配），其余条目照常透传。
//! * 源校验（①→④ 边界）：`TranslationPair` 的 `source` 携带提取侧源文本
//!   时，写入前与当前文本比对，不一致跳过并记入 `WritebackReport`——①与
//!   ④两次解析之间文件被改时位置锚点会指向别的文本（静默错位写是最恶劣
//!   故障模式）；`source: None` = 信任锚点（原行为）。报告口径见 docx 模块
//!   头「源校验」。
//! * 未匹配 id / 空白译文一律忽略。
//!
//! # 部件级交替（[`writeback_epub_alternating`]，rumi「一页原文一页译文」）
//!
//! EPUB 的 spine 部件天然是章/页边界——每个**有命中译文**的 spine 部件后
//! 插入「该部件的纯译文部件」，阅读器里即 真·逐部件交替（三策略里的
//! OriginalPlusAppendix 对这个体验只是退化形态）。与 [`writeback_epub`]
//! 共用同一套解析/重块化/provenance/编辑管线（`plan_epub_edits`，策略
//! 固定 TranslationOnly），差异只在收尾：
//!
//! * 译文部件内容 = 该部件全部命中单元的 TranslationOnly 渲染；部件是完整
//!   合法 XHTML（head/样式/结构块原样），未命中单元原样保留——不是只译文
//!   的碎片页；
//! * 命名 `{原部件名去扩展}.tr.xhtml`，与原部件**同目录**——原部件 head
//!   里 `<link>` 的相对 href 天然不变（无相对路径重算这一坑）；
//! * OPF：manifest 追加 `<item id="{原id}-tr" …/>`（撞名则 -tr2、-tr3…），
//!   spine 在原 `<itemref>` 后插 `<itemref idref="{原id}-tr"/>`；原部件
//!   字节不动（只有 OPF 替换与新增译文部件两处编辑）；
//! * 无任何命中单元（无实际编辑）的部件不插译文部件——避免逐页「相同页
//!   翻两遍」；OPF 非 UTF-8 整体拒绝（译文部件的挂载骨架不可缺，宁响勿哑）；
//! * v1 不动 nav.xhtml / toc.ncx：目录保持原文结构不膨胀，线性翻页为主。

use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::backends::epub::{EpubPlugin, EpubRawBackend};
use crate::emit::BiStrategy;
use crate::error::{DocError, Result};
use crate::model::{Block, BlockKind};
use crate::plugin::FormatPlugin;

use super::html::{scan_html_blocks, HtmlSlot, TR_CLASS};
use super::{
    Edit,
    EntryPayload,
    escape_xml_text,
    escape_xml_text_into,
    open_zip,
    pair_map,
    rewrite_zip,
    rewrite_zip_added,
    WritebackReport,
};

/// epub 双语回写：见模块级文档。`pairs` 的 id 与
/// [`crate::emit::to_translation_units`] 同口径（`p{页}-b{块序}`，页名取
/// Document 页名）；`pair.source` 携带①侧源文本时写入前校验，不一致跳过并
/// 记入报告（宁漏勿错）。失败返回 `corrupt`。
pub fn writeback_epub(
    in_path: impl AsRef<Path>,
    pairs: &[crate::emit::TranslationPair],
    strategy: BiStrategy,
    out: impl AsRef<Path>,
) -> crate::error::Result<crate::writeback::WritebackReport> {
    let in_path = in_path.as_ref();
    let out = out.as_ref();
    let mut plan = plan_epub_edits(in_path, pairs, strategy)?;
    let mut report = std::mem::take(&mut plan.report);

    // F. 改写并重打包（非 UTF-8 条目不改写，防编码声明失配）。部件产出 =
    // 原串 + 编辑序列（Spans 流式直写）——不再拼第二份部件全量 String。
    let mut replaced: Vec<(String, EntryPayload<'_>)> = Vec::new();
    let parts_len = plan.parts.len(); // 迭代借用期内不再借用 plan.parts 其余字段
    for (i, part) in plan.parts.iter().enumerate() {
        if plan.edits[i].is_empty() {
            continue;
        }
        if !part.is_utf8 {
            report.skip(part.name.clone(), "部件非 UTF-8（防编码声明失配），未改写");
            continue;
        }
        // written 只计实际落盘改写的部件（规划期逐单元累计；附录条目随最后
        // 部件的改写计入）
        report.written += plan.part_units[i];
        if strategy == BiStrategy::OriginalPlusAppendix && i + 1 == parts_len {
            report.written += plan.appendix_entries;
        }
        let edits = std::mem::take(&mut plan.edits[i]);
        replaced.push((
            part.name.clone(),
            EntryPayload::Spans { original: &part.xhtml, edits },
        ));
    }
    rewrite_zip(in_path, out, &replaced)?;
    Ok(report)
}

/// EPUB 部件级交替：spine 每个有命中译文的部件后插入「该部件的纯译文部件」
/// ——阅读器里即 真·一页原文一页译文（部件=章/页边界）。`pairs` 的
/// id 与 [`crate::emit::to_translation_units`] 同口径（源校验同
/// [`writeback_epub`]）；无任何命中单元（无实际编辑）的部件不插译文部件
/// （避免逐页「相同页翻两遍」）。OPF 非 UTF-8 返回 `corrupt`（译文部件的
/// 挂载骨架不可缺，见模块级文档）；其余失败同样返回 `corrupt`。
pub fn writeback_epub_alternating(
    in_path: impl AsRef<Path>,
    pairs: &[crate::emit::TranslationPair],
    out: impl AsRef<Path>,
) -> crate::error::Result<crate::writeback::WritebackReport> {
    let in_path = in_path.as_ref();
    let out = out.as_ref();

    // A–E 共用管线；策略固定 TranslationOnly——译文部件 = 该部件全部命中
    // 单元的纯译文渲染（未命中单元原样，部件仍是完整合法 XHTML）。
    let mut plan = plan_epub_edits(in_path, pairs, BiStrategy::TranslationOnly)?;
    let mut report = std::mem::take(&mut plan.report);

    // OPF 通道：包内路径 + 文本（非 UTF-8 整体拒绝，见函数头）。
    let (opf_name, opf_xml) = opf_channel(in_path)?;
    // 全 manifest id 的查重集合（撞名防御不限于 spine 部件之间）。
    let (items, _) = parse_opf_spine(&opf_xml)?;
    let mut used_ids: std::collections::HashSet<String> =
        items.into_iter().map(|(id, _)| id).collect();
    // OPF 插入点：`</manifest>` 前（新 item 统一挂这里）+ 各原部件
    // itemref 之后（译文 itemref 原位插入，翻页序即 原/译交替）。
    let points = opf_insert_points(&opf_xml, &plan.parts)?;

    // 译文部件产出 = 原部件 + 编辑（Spans 流式直写，部件全量的第二份
    // String 不再驻留）；OPF 产出同款。
    let mut replaced: Vec<(String, EntryPayload<'_>)> = Vec::new();
    let mut added: Vec<(String, EntryPayload<'_>)> = Vec::new();
    let mut opf_edits: Vec<Edit> = Vec::new();
    let mut manifest_items = String::new();
    let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();

    for (i, part) in plan.parts.iter().enumerate() {
        let edits = std::mem::take(&mut plan.edits[i]);
        if edits.is_empty() {
            continue; // 无命中单元（无实际编辑）→ 不插译文部件（防「相同页翻两遍」）
        }
        if !part.is_utf8 {
            // 非 UTF-8 部件不改写（与 writeback_epub 同款守卫）：不插译文页
            report.skip(
                part.name.clone(),
                "部件非 UTF-8（防编码声明失配），未插译文部件",
            );
            continue;
        }
        let tr_name = tr_part_name(&part.name);
        // 同一部件在 spine 重复出现（EPUB3 违规形态）：只挂一次译文部件
        if !seen_names.insert(tr_name.clone()) {
            report.skip(part.name.clone(), "部件在 spine 重复出现，未插译文部件");
            continue;
        }
        report.written += plan.part_units[i];
        let tr_id = tr_manifest_id(&part.id, &mut used_ids);
        added.push((tr_name, EntryPayload::Spans { original: &part.xhtml, edits }));
        manifest_items.push_str(&format!(
            "<item id=\"{tr_id}\" href=\"{}\" media-type=\"application/xhtml+xml\"/>",
            tr_part_href(&part.href),
        ));
        let pos = points.itemrefs.get(&part.id).copied().ok_or_else(|| {
            DocError::corrupt(format!("OPF spine 缺部件 {} 的 itemref", part.id))
        })?;
        opf_edits.push(Edit::Insert(pos, format!("<itemref idref=\"{tr_id}\"/>")));
    }

    if added.is_empty() {
        // 全书无命中：输出 = 原包透传（OPF 也不动）
        return rewrite_zip(in_path, out, &[]).map(|_| report);
    }
    opf_edits.push(Edit::Insert(points.manifest, manifest_items));
    replaced.push((
        opf_name,
        EntryPayload::Spans { original: &opf_xml, edits: opf_edits },
    ));
    rewrite_zip_added(in_path, out, &replaced, &added)?;
    Ok(report)
}

// ---------------------------------------------------------------------------
// 回写共用前半（A–E）：两种回写形态的公共管线
// ---------------------------------------------------------------------------

/// [`plan_epub_edits`] 的产物：spine 部件通道 + 逐部件编辑 + 报告素材。
/// `writeback_epub` 拿它替换原部件字节；`writeback_epub_alternating` 拿它
/// 另立译文部件。
struct EpubPlan {
    /// spine 部件通道（id/href 供 alternating 派生译文部件的 OPF 条目）。
    parts: Vec<SpinePart>,
    /// 逐部件编辑（与 parts 同下标；空 = 该部件无命中/无编辑）。
    edits: Vec<Vec<Edit>>,
    /// 每部件「已产出编辑的单元数」（written 素材；部件实际改写 / 译文
    /// 部件实际插入时才计入报告——规划了编辑但没落盘不算写入）。
    part_units: Vec<usize>,
    /// 附录条目数（OriginalPlusAppendix；附录编辑落在最后部件，随其改写
    /// 计入 written）。
    appendix_entries: usize,
    /// 规划期记下的跳过（源校验/守卫/结构，配对处能对到单元 id 的记 id）；
    /// 收尾时并入最终报告。
    report: WritebackReport,
}

/// A–E 公共管线：权威解析 → spine 部件 → 重块化 → provenance → 按策略
/// 产逐部件编辑（含 OriginalPlusAppendix 的附录追加）。两种回写形态的
/// 差异全部在各自收尾（替换原部件字节 vs 另立译文部件 + OPF 编辑）。
/// 报告：源校验/守卫/结构跳过在配对处记入 `report`，written 素材按部件
/// 累计（收尾方决定哪些部件真正落盘）。
fn plan_epub_edits(
    in_path: &Path,
    pairs: &[crate::emit::TranslationPair],
    strategy: BiStrategy,
) -> Result<EpubPlan> {
    // A. 权威解析（单遍读取：顺带返回 spine 部件元信息与 UTF-8 判定，
    //    免二次解包读取全部 XHTML 部件）
    let (mut raw, spine_info) = EpubRawBackend::default().parse_with_spine_info(in_path)?;
    let doc = EpubPlugin.assemble(&raw);
    // 单元流全量（含表格格单元 kind = Table）：块级候选按块序消费、表格格
    // 在表格位逐格消费（见主循环的 Table 分支），两段消费拼满同一单元流。
    let units = crate::emit::to_translation_units(&doc);
    let map = pair_map(pairs);
    let mut report = WritebackReport::default();
    let mut appendix_entries = 0usize;

    // B. 直接从单遍解析产物搬移 XHTML 零拷贝构建 spine 部件通道
    if spine_info.len() != raw.pages.len() {
        return Err(DocError::corrupt(
            "epub spine 对齐失败：部件通道与解析器页数不一致",
        ));
    }
    let parts: Vec<SpinePart> = spine_info
        .into_iter()
        .zip(raw.pages.iter_mut())
        .map(|(info, rp)| {
            let xhtml = rp
                .items
                .first_mut()
                .map(|it| std::mem::take(&mut it.text))
                .unwrap_or_default();
            SpinePart {
                name: info.name,
                is_utf8: info.is_utf8,
                xhtml,
                id: info.id,
                href: info.href,
            }
        })
        .collect();
    let mut part_units = vec![0usize; parts.len()];

    // C. 逐 spine 文档重块化（parse_blocks 同口径扫描，带 span）
    let mut slots: Vec<Vec<HtmlSlot>> = Vec::with_capacity(parts.len());
    let mut body_closes: Vec<Option<usize>> = Vec::with_capacity(parts.len());
    for part in &parts {
        let (s, bc) = scan_html_blocks(&part.xhtml);
        slots.push(s);
        body_closes.push(bc);
    }

    // D. Document 页 → raw 块 provenance（assemble 同口径）
    let prov = page_provenance(&raw.pages, &slots)?;
    if prov.len() != doc.pages.len() {
        return Err(DocError::corrupt(
            "epub 对齐失败：provenance 页数与 Document 不一致",
        ));
    }

    // E. 单元 ↔（页, 页内块）与 units[] 严格同序（同一过滤口径），逐策略产编辑
    let mut edits: Vec<Vec<Edit>> = (0..parts.len()).map(|_| Vec::new()).collect();
    let mut cursor = 0usize;
    for (page_idx, page) in doc.pages.iter().enumerate() {
        let doc_i = prov[page_idx].doc;
        let raw_slots = &slots[doc_i];
        for (b_idx, b) in page.blocks.iter().enumerate() {
            if b.kind == BlockKind::Table {
                // 表格格级回写（wave2）：仅切节页有 Table 块（坍缩页的表格
                // 文本已并入段落单元，见模块头「单节坍缩边界」）。扫描格序列
                // ↔ 格单元顺序配对 + 文本守卫；OriginalPlusAppendix 表格原样
                // （格译文不进附录）。无 rows 结构的 Table 块防御性跳过。
                if b.table.is_none() {
                    continue;
                }
                let slot = &raw_slots[prov[page_idx].blocks[b_idx]];
                for cell in &slot.cells {
                    let Some(unit) = units.get(cursor) else { break };
                    cursor += 1;
                    // 译文查找先行：无译文/空白 = 正常未翻译，守卫不记报告
                    let Some((tr, src_opt)) = map.get(unit.id.as_str()) else {
                        continue;
                    };
                    let tr = tr.trim();
                    if tr.is_empty() {
                        continue;
                    }
                    // 双保险：格文本 ≠ 单元文本 → 该格不写（宁漏勿错；单元照常消费）
                    if unit.kind != BlockKind::Table || cell.text != unit.text {
                        report.skip(unit.id.clone(), "文本守卫不一致");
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
                    let before = edits[doc_i].len();
                    match strategy {
                        BiStrategy::BilingualInline => {
                            // 格内容终点（闭标签前）插 <br class="docforge-tr"/> + 译文
                            let mut s = String::with_capacity(TR_CLASS.len() + tr.len() + 20);
                            s.push_str("<br class=\"");
                            s.push_str(TR_CLASS);
                            s.push_str("\"/>");
                            escape_xml_text_into(tr, &mut s);
                            edits[doc_i].push(Edit::Insert(cell.end, s));
                        }
                        BiStrategy::TranslationOnly => {
                            // 格内首文本节点换译文、其余清空（与段落同款）
                            for (k, (s, e)) in cell.text_spans.iter().enumerate() {
                                if k == 0 {
                                    edits[doc_i]
                                        .push(Edit::Replace(*s, *e, escape_xml_text(tr)));
                                } else {
                                    edits[doc_i].push(Edit::Replace(*s, *e, String::new()));
                                }
                            }
                        }
                        BiStrategy::OriginalPlusAppendix => {}
                    }
                    // 报告：产出编辑的格计 written；有译文但零编辑（格内无
                    // 文本节点）记结构跳过；附录策略格不在此写（附录集中处理）
                    if edits[doc_i].len() > before {
                        part_units[doc_i] += 1;
                    } else if strategy != BiStrategy::OriginalPlusAppendix {
                        report.skip(unit.id.clone(), "结构限制（格内无文本节点）");
                    }
                }
                continue;
            }
            let t = b.content.trim();
            if !crate::emit::is_translatable(b.kind) || t.is_empty() || t.chars().count() < 2 {
                continue;
            }
            let unit = &units[cursor];
            cursor += 1;
            // 译文查找先行：无译文/空白 = 正常未翻译，守卫不记报告
            let Some((tr, src_opt)) = map.get(unit.id.as_str()) else {
                continue;
            };
            let tr = tr.trim();
            if tr.is_empty() {
                continue;
            }
            // 单元 → 贡献 raw 块（切节页：单块；坍缩页：全部非空块）
            let (contrib, expect_text) = if prov[page_idx].collapsed {
                let idxs = prov[page_idx].blocks.clone();
                let joined = idxs
                    .iter()
                    .map(|&i| raw_slots[i].text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                (idxs, joined)
            } else {
                let i = prov[page_idx].blocks[b_idx];
                (vec![i], raw_slots[i].text.clone())
            };
            // 双保险：重块化文本必须与权威单元文本一致
            if expect_text != unit.text {
                report.skip(unit.id.clone(), "文本守卫不一致");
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
            let before = edits[doc_i].len();
            match strategy {
                BiStrategy::BilingualInline => {
                    // 插在最后一块之后；无块回退的全文 span 钳进 </body> 前
                    let mut pos = raw_slots[contrib[contrib.len() - 1]].end;
                    if let Some(bc) = body_closes[doc_i] {
                        pos = pos.min(bc);
                    }
                    let mut s = String::with_capacity(TR_CLASS.len() + tr.len() + 20);
                    s.push_str("<p class=\"");
                    s.push_str(TR_CLASS);
                    s.push_str("\">");
                    escape_xml_text_into(tr, &mut s);
                    s.push_str("</p>");
                    edits[doc_i].push(Edit::Insert(pos, s));
                }
                BiStrategy::TranslationOnly => {
                    // 首个贡献块的首文本节点换译文；其余可翻译块的文本节点清空。
                    // Image/Code 结构块的文本不动；坍缩页贡献块中的 Table 槽位
                    // 同样不动（坍缩页无格单元，见模块头「单节坍缩边界」）。
                    let mut first = true;
                    for i in &contrib {
                        let slot = &raw_slots[*i];
                        if !matches!(
                            slot.kind,
                            BlockKind::Heading
                                | BlockKind::Paragraph
                                | BlockKind::Quote
                                | BlockKind::List
                        ) {
                            continue;
                        }
                        for (s, e) in &slot.text_spans {
                            if first {
                                edits[doc_i].push(Edit::Replace(*s, *e, escape_xml_text(tr)));
                                first = false;
                            } else {
                                edits[doc_i].push(Edit::Replace(*s, *e, String::new()));
                            }
                        }
                    }
                }
                BiStrategy::OriginalPlusAppendix => {
                    // 末尾统一追加（见下）
                }
            }
            // 报告：产出编辑的单元计 written；有译文但零编辑（贡献块皆无
            // 可写文本位）记结构跳过；附录策略单元在附录处集中计入
            if edits[doc_i].len() > before {
                part_units[doc_i] += 1;
            } else if strategy != BiStrategy::OriginalPlusAppendix {
                report.skip(unit.id.clone(), "结构限制（无可写文本位）");
            }
        }
    }

    // Appendix：正文不动，最后 spine 文档 `</body>` 前追加「译文」小节
    if strategy == BiStrategy::OriginalPlusAppendix && !units.is_empty() && !parts.is_empty() {
        let mut matched: Vec<&str> = Vec::new();
        for u in units.iter() {
            let Some((t, _src)) = map.get(u.id.as_str()) else {
                continue;
            };
            let t = t.trim();
            if t.is_empty() {
                continue;
            }
            // 表格格译文不进附录（附录是段落流；表格正文原样）——有译文
            // 但未写入，记跳过
            if u.kind == BlockKind::Table {
                report.skip(u.id.clone(), "结构限制（附录不含表格）");
            } else {
                matched.push(t);
            }
        }
        if !matched.is_empty() {
            appendix_entries = matched.len();
            let doc_i = parts.len() - 1;
            let mut appendix = String::from("<h2>译文</h2>");
            for tr in matched {
                appendix.push_str("<p>");
                escape_xml_text_into(tr, &mut appendix);
                appendix.push_str("</p>");
            }
            let pos = body_closes[doc_i].unwrap_or(parts[doc_i].xhtml.len());
            edits[doc_i].push(Edit::Insert(pos, appendix));
        }
    }

    Ok(EpubPlan {
        parts,
        edits,
        part_units,
        appendix_entries,
        report,
    })
}

// ---------------------------------------------------------------------------
// 译文部件命名 / id 派生（alternating）
// ---------------------------------------------------------------------------

/// 译文部件包内名：`{原部件名去扩展}.tr.xhtml`（与原部件同目录——原部件
/// head 里 `<link>` 的相对 href 天然不变，无相对路径重算）。
fn tr_part_name(name: &str) -> String {
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    format!("{stem}.tr.xhtml")
}

/// 译文部件的 manifest href：原 href 换末段文件名（同目录命名 ⇒ 目录段
/// 原样）。与 [`tr_part_name`] 自洽：`resolve(opf_dir, tr_href)` 恰等于
/// `tr_part_name(resolve(opf_dir, href))`（resolve 逐段归一路径，末段文件
/// 名原样拼接）。
fn tr_part_href(href: &str) -> String {
    let href = href.split('#').next().unwrap_or(href);
    match href.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/{}", tr_part_name(file)),
        None => tr_part_name(href),
    }
}

/// 译文 manifest id：`{原 id}-tr`；已被占用则 `-tr2`、`-tr3`…（手工件 /
/// 重复处理的书撞名防御）。新 id 即刻入集合——同书多次派生互不撞名。
fn tr_manifest_id(orig: &str, used: &mut std::collections::HashSet<String>) -> String {
    let mut n = 1usize;
    loop {
        let cand = if n == 1 {
            format!("{orig}-tr")
        } else {
            format!("{orig}-tr{n}")
        };
        if !used.contains(&cand) {
            used.insert(cand.clone());
            return cand;
        }
        n += 1;
    }
}

// ---------------------------------------------------------------------------
// Document 页 → raw 块 provenance（assemble_impl 同口径的复刻）
// ---------------------------------------------------------------------------

/// 一个 Document 页的归属：来自哪个 spine 文档、覆盖哪些 raw 块。
struct PageProv {
    /// 所属 spine 文档下标（= raw.pages / parts 下标）。
    doc: usize,
    /// 是否单节坍缩页（Document 页只有一段合并文本）。
    collapsed: bool,
    /// 页对应的 raw 块下标（坍缩页 = 全部非空块；切节页 = 该节的块下标序列）。
    blocks: Vec<usize>,
}

/// 复刻 `EpubPlugin::assemble_impl` 的分页判定：纯图/空白页不成章；
/// `sections`（层级自适应切节）多节 → 每节一页；单节 → 坍缩页。
fn page_provenance(
    raw_pages: &[crate::plugin::RawPage],
    slots: &[Vec<HtmlSlot>],
) -> Result<Vec<PageProv>> {
    let mut out = Vec::new();
    for (doc_i, rp) in raw_pages.iter().enumerate() {
        if rp.items.is_empty() {
            continue;
        }
        let raw_slots = &slots[doc_i];
        if raw_slots.iter().all(|s| s.text.is_empty()) {
            continue; // 纯图/空白页不成章（与 assemble 同口径）
        }
        // 复用提取侧的切节函数（层级自适应 h2→h3→h4 必须同源）
        let blocks_for_cut: Vec<Block> = raw_slots
            .iter()
            .map(|s| Block {
                kind: s.kind,
                content: s.text.clone(),
                level: s.level,
                ..Default::default()
            })
            .collect();
        let secs = crate::backends::epub::sections(&blocks_for_cut);
        if secs.len() > 1 {
            for (_title, idxs) in secs {
                out.push(PageProv {
                    doc: doc_i,
                    collapsed: false,
                    blocks: idxs,
                });
            }
            continue;
        }
        out.push(PageProv {
            doc: doc_i,
            collapsed: true,
            blocks: (0..raw_slots.len())
                .filter(|&i| !raw_slots[i].text.is_empty())
                .collect(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// spine 部件通道（镜像 backends/epub.rs 的容器→OPF→spine 循环）
// ---------------------------------------------------------------------------

struct SpinePart {
    /// 包内路径（ZIP 条目名）。
    name: String,
    /// 原始字节是否为合法 UTF-8（非 UTF-8 部件不改写，防编码声明失配）。
    is_utf8: bool,
    /// 与提取侧 `decode_entry` 同口径解码出的 XHTML。
    xhtml: String,
    /// manifest id（= spine idref；alternating 的译文 id 派生基）。
    id: String,
    /// manifest href（OPF 目录相对路径，未 resolve；alternating 的译文
    /// href 派生基）。
    href: String,
}

/// 条目解码（镜像 `backends/epub.rs::decode_entry`）：
/// UTF-8 直取 → XML 声明嗅探（`encoding` feature 下 encoding_rs）→ 统一解码链兜底。
fn decode_entry(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let head = &bytes[..bytes.len().min(1024)];
    let head_lossy = String::from_utf8_lossy(head);
    if let Some(enc) = head_lossy
        .split("encoding")
        .nth(1)
        .and_then(|rest| {
            rest.trim_start()
                .strip_prefix('=')
                .map(|r| r.trim_start().trim_start_matches('"').trim_start_matches('\''))
        })
        .and_then(|r| r.split(['"', '\'', ' ', '?']).next())
        .map(str::to_ascii_lowercase)
    {
        #[cfg(feature = "encoding")]
        {
            for label in [&enc, &enc.replace('_', "-")] {
                if let Some(cs) = encoding_rs::Encoding::for_label(label.as_bytes()) {
                    if cs == encoding_rs::UTF_8 {
                        break;
                    }
                    let (s, _, had_err) = cs.decode(bytes);
                    if !had_err {
                        return s.into_owned();
                    }
                }
            }
        }
        let _ = enc;
    }
    crate::encoding::decode(bytes.to_vec())
}

fn read_entry_bytes(
    zip: &mut zip::ZipArchive<std::fs::File>,
    name: &str,
) -> Result<Option<Vec<u8>>> {
    match zip.by_name(name) {
        Ok(mut f) => {
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut buf)
                .map_err(|e| DocError::corrupt(format!("读取 {name} 失败: {e}")))?;
            Ok(Some(buf))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(e) => Err(DocError::corrupt(format!("ZIP 读取 {name} 失败: {e}"))),
    }
}

/// container.xml → rootfile 的 OPF 包内路径（spine_parts 与 opf_channel
/// 共用的容器定位头）。
fn root_opf_path(zip: &mut zip::ZipArchive<std::fs::File>) -> Result<String> {
    let container = read_entry_bytes(zip, "META-INF/container.xml")?
        .map(|b| decode_entry(&b))
        .ok_or_else(|| DocError::corrupt("EPUB 缺 META-INF/container.xml"))?;
    crate::backends::epub::find_rootfile(&container)?
        .ok_or_else(|| DocError::corrupt("container.xml 缺 rootfile"))
}

/// OPF 通道（alternating 专用）：包内路径 + 解码文本。OPF 非 UTF-8 → Err：
/// OPF 是全部译文部件的挂载骨架，静默跳过会产出「有条目无挂载」的哑书，
/// 这里宁响勿哑（EPUB OCF 规范本就要求 OPF 用 UTF-8/UTF-16）。
fn opf_channel(path: &Path) -> Result<(String, String)> {
    let mut zip = open_zip(path)?;
    let opf_path = root_opf_path(&mut zip)?;
    let bytes = read_entry_bytes(&mut zip, &opf_path)?
        .ok_or_else(|| DocError::corrupt(format!("EPUB 缺 OPF: {opf_path}")))?;
    if std::str::from_utf8(&bytes).is_err() {
        return Err(DocError::corrupt(format!("EPUB OPF 非 UTF-8: {opf_path}")));
    }
    Ok((opf_path, decode_entry(&bytes)))
}

/// 元素某属性的原始值（未反转义——回写侧把这些值原样拼回 XML，已转义
/// 形态保持合法；quick-xml 的 `value` 即原始字节）。
fn xml_attr(e: &quick_xml::events::BytesStart, k: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == k)
        .map(|a| a.value.to_string())
}

/// OPF 只取 manifest `(id, href)` 与 spine `(idref, linear)`（导航/封面与回写无关）。
#[allow(clippy::type_complexity)]
fn parse_opf_spine(xml: &str) -> Result<(Vec<(String, String)>, Vec<(String, bool)>)> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut items = Vec::new();
    let mut spine = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let name = e.local_name().as_ref().to_string();
                match name.as_str() {
                    "item" => {
                        if let (Some(id), Some(href)) = (xml_attr(e, "id"), xml_attr(e, "href")) {
                            items.push((id, href));
                        }
                    }
                    "itemref" => {
                        if let Some(idref) = xml_attr(e, "idref") {
                            let linear = xml_attr(e, "linear").map(|v| v != "no").unwrap_or(true);
                            spine.push((idref, linear));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("OPF 解析失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok((items, spine))
}

/// OPF 插入点扫描：`</manifest>` 之前（新 `<item>` 的统一插入位）+ 各
/// spine 部件 `<itemref>` 元素之后（译文 itemref 的原位插入位）。
struct OpfInsertPoints {
    /// `</manifest>` 的 `<` 偏移（manifest 条目统一插这里）。
    manifest: usize,
    /// 部件 id → 其 itemref 元素终点（闭标签 `>` 之后）。
    itemrefs: std::collections::HashMap<String, usize>,
}

/// 一次 quick_xml 扫描拿全部插入位（`buffer_position` = 刚读完的事件终点，
/// 对 `Reader::from_str` 即源串字节偏移）。itemref 覆盖自闭合与
/// Start/End 对两种形态；manifest 取 End 事件终点回退闭标签长度——
/// `e.name()` 是含前缀的原始名，长度精确（XML 闭标签不可能带属性）。
fn opf_insert_points(opf_xml: &str, parts: &[SpinePart]) -> Result<OpfInsertPoints> {
    let mut reader = Reader::from_str(opf_xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let wanted: std::collections::HashSet<&str> = parts.iter().map(|p| p.id.as_str()).collect();
    let mut itemrefs = std::collections::HashMap::new();
    let mut manifest = None;
    let mut pending: Option<String> = None; // Start 形态 itemref：等它的 End
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                if e.local_name().as_ref() == "itemref" {
                    if let Some(id) =
                        xml_attr(e, "idref").filter(|id| wanted.contains(id.as_str()))
                    {
                        pending = Some(id);
                    }
                }
            }
            Ok(Event::Empty(ref e)) => {
                if e.local_name().as_ref() == "itemref" {
                    if let Some(id) =
                        xml_attr(e, "idref").filter(|id| wanted.contains(id.as_str()))
                    {
                        itemrefs.insert(id, reader.buffer_position() as usize);
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let raw = e.name();
                if raw.local_name().as_ref() == "itemref" {
                    if let Some(id) = pending.take() {
                        itemrefs.insert(id, reader.buffer_position() as usize);
                    }
                } else if raw.local_name().as_ref() == "manifest" {
                    manifest =
                        Some(reader.buffer_position() as usize - (raw.as_ref().len() + 3));
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("OPF 解析失败: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(OpfInsertPoints {
        manifest: manifest.ok_or_else(|| DocError::corrupt("OPF 缺 </manifest> 闭标签"))?,
        itemrefs,
    })
}

// [`rewrite_zip`] 的带新增变体已上收 writeback::zip_util（`rewrite_zip_added`）：
// 本文件原先镜像一份是因共用件不支持 `added`，上收后 alternating 直接
// `use super::rewrite_zip_added`（mimetype 首条目 + Stored、既有条目原序
// 透传、added 追加在末尾、raw copy 直拷、Spans 载荷切片交替直写等约定
// 全部只有一份实现）。

// ---------------------------------------------------------------------------
// XHTML 候选位扫描：已抽到 writeback::html 共用（本文件逐 spine 文档调用，
// html 单文件回写对整篇调用一次）——见 super::html::scan_html_blocks / HtmlSlot。
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "epub_tests.rs"]
mod tests;
