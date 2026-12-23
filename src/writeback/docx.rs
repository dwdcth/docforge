// docforge 新增（翻译闭环①写侧）：docx 双语回写。
//! DOCX 双语回写：解包原 ZIP → 重解析建立块序对齐 → 改写 `word/document.xml`
//! → 其余部件字节透传，重打包到 `out`。
//!
//! # 对齐口径（单元流 ↔ 可翻译位，由解析侧单遍发号保证）
//!
//! * 位序列不再独立扫描（影子割接）：`DocxRawBackend::parse_with_spans`
//!   在既有解析一遍内顺带发号产旁路槽位表 `DocxSlotSidecar`，可翻译位由
//!   `slots_from_sidecar` 按 [`crate::model::SourceToken`] 信物从中解析——
//!   「第 k 单元 ↔ 第 k 位」从两套枚举的人工镜像收敛为同一枚举的信物寻址，
//!   结构上不可能漂移（发号规则见 `DocxSlotSidecar` 文档）：
//!   - 段落位：body 直属（及 sdt 内）trim 非空 + 字符数 ≥ 2 的 `w:p`
//!     （与单元流同口径；< 2 字符的段落有槽位但无单元，自然不消费）；
//!     自闭合 `<w:p/>` 无文本，不占位；
//!   - 格位：`w:tbl` 内 trim 非空的 `w:tc`（格阈值恒 1 = trim 非空即收，
//!     不受段落位 ≥2 字符约束）。网格口径与解析侧 `extract_table_rows`
//!     同一实现：**一格一列**——对 `gridSpan`/`vMerge` 不做展开，
//!     `TableData.rows` 的行 = `w:tr` 文档序、列 = `w:tc` 在其 `w:tr` 内的
//!     文档序，空格在网格占列但不发单元；格文本 = 格内直接子级 `w:p` 的
//!     非空段（trim）join `\n`（嵌套表按解析侧口径展平同位并入）。行/列
//!     坐标由提取侧锚点（`-r{行}c{列}`）承载，回写只按信物寻址配对，不做
//!     坐标换算；
//!   - `w:tbl` 子树内的 `w:p` 属于格（或嵌套表），不再是正文段落位——与
//!     解析侧一致。
//! * 文本提取语义与解析侧 `extract_para` 相同（同一实现，无镜像）：只收
//!   `w:t` 文本（含实体解码 / CDATA），`w:tab`→`\t`、`w:br`/`w:cr`→`\n`、
//!   `w:noBreakHyphen`→`-`；文本框等嵌套 `w:p` 的 `w:t` 并入外层段落文本。
//!   `mc:Fallback` 子树同步跳过（β 红利缺陷①）：Choice/Fallback 内容完全
//!   相同，只提取/改写 Choice 分支，Fallback 字节原样（现代渲染器全覆盖；
//!   极老阅读器看未译 Fallback 可接受）。
//! * 段落位 TranslationOnly 双路径（β 红利缺陷②：首 run 样式劫持修复）：
//!   段内无内联物件（判据采集见解析侧 `extract_para`：drawing/pict/object/
//!   oMath/脚注尾注引用/fldSimple 之一即物件；tab/br/cr/noBreakHyphen 等
//!   布局承载元素同判物件——快路径整段净荷替换会删掉它们（软换行段落变
//!   单行、tab 位/分页符丢失））时走**快路径**——
//!   pPr 之后的整段净荷替换为单个干净 run（主导 rPr 原字节切片 + 恒带
//!   preserve 的合成 `w:t`）。主导样式 = 段内可见字符最多的 run 直属 rPr
//!   （上下标 run 不参选；无 rPr 的 run 胜出则不带切片）——译文不再被恰巧
//!   排在段首的角标/装饰 run 劫持样式，普通段落整段替换零损失。含内联物件
//!   （图/框/域/分页符）的段落走**保真路径**：维持「首 `w:t` 换译文、其余
//!   清空」旧口径，物件字节原样。快路径的合成 `w:t` 恒带 preserve，
//!   `xml:space` 条件补对它天然满足（保真路径维持 `preserve_space_tag_edit`
//!   原逻辑）；净荷区间不包住全部 `w:t`（漂移防御）也落保真路径。格位不
//!   参与双路径（格内首 `w:t` 换译口径不变）。
//! * BilingualInline 译段 run 样式口径变化（β 红利兑现）：**正文段落**追加
//!   译段的 run 切主导 rPr 原字节切片（双语对照的译文沿用原文主导样式，不
//!   再极简无 rPr）；**表格格内**追加译段维持 9pt 最小 rPr（窄列长译文防
//!   撑乱，见下方表格口径）。主导 run 无 rPr 时正文译段不带切片，与旧形态
//!   字节一致。
//! * 双保险（守卫保留）：每个位与对应单元做文本一致性比对（格位同款），
//!   不一致跳过该位不写、单元照常消费保流对齐——宁漏勿错。位与单元同源后
//!   守卫退化为不变量检查（触发即信物缺失落空位 / 发号↔展开漂移），①→④
//!   边界的真正把关是下面的源校验。
//! * 源校验（①→④ 边界）：[`crate::emit::TranslationPair`] 的 `source` 携带
//!   提取侧源文本时，写入前与当前位文本比对，不一致跳过并记入
//!   [`WritebackReport`]——①与④两次解析之间文件被改时位置锚点会指向别的
//!   文本，守卫两侧都来自④拦不住这种漂移（静默错位写是最恶劣故障模式）；
//!   `source: None` = 信任锚点（原行为）。报告口径：written = 实际写入
//!   （含格），skipped 收源校验失败 / 文本守卫失败 / 结构跳过（嵌套表格、
//!   无文本节点、附录不含表格、单元无对应位等）。
//! * 三策略的表格口径：`TranslationOnly` 格内首 `w:t` 换译文、其余清空
//!   （多段落格的其余段一并清空——重解析格文本 = 译文，与提取侧 join 口径
//!   一致）；`BilingualInline` 格内最后一个 `w:p` 之后追加译段（复制格内
//!   首段 `w:pPr`；译文 run 带全新最小 `w:rPr`，固定小字号 `w:sz`/`w:szCs`
//!   = 18 半点 = 9pt——窄列长译文会把表格撑乱，小字号显著缓解；不复制原
//!   run 的 rPr，run 级属性本就不该跨语言复制，字体由主题默认继承；固定
//!   9pt 不解析 styles.xml 继承链（成本不成比例），对正文 10.5-12pt 是
//!   明确的"译文辅文"层级，未来可做样式感知；不用 `w:br` 软换行——会破
//!   docx 表格行高语义）；
//!   `OriginalPlusAppendix` 表格不进附录（附录只收段落/标题位），格位照常
//!   配对消费保流对齐、正文表格原样不动。
//! * v1 简化（写入侧，文本守卫兜底）：含嵌套表的格不写（清空/追加会破坏
//!   嵌套表文本或留 `,` 展平残留），格位照常占位；格内富文本 run 结构只保
//!   留不清（同段落的 TranslationOnly 简化口径）。
//! * `w:sdt`（内容控件，正文里多为 TOC）：子树内的 `w:p` 照常发号成段落位
//!   （与解析侧 `extract_sdt_items` 同一枚举）。已知上游特性：该函数的深度
//!   计数在提取段落后不回落，sdt 之后的表格会被吞进 sdt 循环、其段落被当
//!   正文段落提取——位与单元同源后不存在旧独立扫描器的口径分叉，两侧一致
//!   按解析侧枚举配对（与 Python 参考实现的枚举差异仍由源校验把关）。
//!
//! # 节交替（[`writeback_docx_alternating`]，rumi「一页原文一页译文」#12）
//!
//! Word 无真页，最近的页边界是分节符（段落 pPr 内 `w:sectPr` 标该节结束；
//! body 末尾裸 `w:sectPr` 标最后一节）与分页符（run 内 `<w:br w:type="page"/>`）。
//! 按这些边界把 body 内容切段（解析侧不识别节/分页——分段纯是回写侧 XML 层
//! 的事），每**有命中编辑**的原文段后插「该段的纯译文段」，即
//! `writeback_epub_alternating`（epub 部件交替，epub 侧同形态）在
//! docx 的对应物：命中 = 有实际落盘编辑（守卫/结构跳过不算），无命中段不插
//! 译文段（避免原样页翻两遍）。译文段 = 该段 XML 子串平移套用同一套
//! TranslationOnly 逐位置编辑（段落/格位口径不变，未命中单元原样保留——译文
//! 段是完整合法的正文拷贝，含表格等结构块），不另写渲染；原文段字节不动
//! （只插入）。
//!
//! 节保真 / 分页语义载体（两案金测后定稿，见 `assemble_alternating`）：
//! 分节切的段**不追加任何载体段**——译文段是原段字节拷贝、段内自带同一节
//! 符段落，译文节属性逐字节保真（同页向/页眉页脚，headerReference 的 rId
//! 多节共享合法），前后换页均由拷贝节符自带（默认 nextPage 起新页）。设计
//! 稿的「译文段末追加 sectPr 拷贝段」经金测分析否决：译文段内已有拷贝节符，
//! 再追加一节符段会产生只含一个空段的「空节」，渲染为译文与下一段原文之间
//! 的空白页。尾节（body 裸 sectPr）/退化段/分页符细分段中段首无分页者，译
//! 文段前插独立分页段 `PAGE_BREAK_P`（`w:br w:type="page"` 硬分页）；尾节
//! 译文随下一节属性——裸 sectPr 即本节原属性，保真等价；段首自带分页段落
//! 的细分段，译文段拷贝自带段首分页，同样不另插（否则空白页）。
//!
//! # 回写保真小项
//!
//! * BilingualInline 追加段的节符防御：原段是节尾段（pPr 内含 `w:sectPr`）
//!   时，追加段只克隆 pPr 的非节符部分（`apply_inline` / `strip_sectpr`）
//!   ——复制节符 = 译文段自带换页边界，双语段之间多出一页空白（与上文金
//!   测否决案同根因）。
//! * TranslationOnly 原地替换的 `xml:space` 条件补（`translation_only_edits`
//!   / `preserve_space_tag_edit`）：译文原文首/尾带空白且原 `w:t` 标签未带
//!   `xml:space` 时补 `preserve`——合成段落恒带 preserve（防 Word 吞空格），
//!   原地替换路径原来没有，两条写入路径口径对齐。

use std::collections::HashMap;
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::backends::office::docx::{DocxRawBackend, DocxSlot, DocxSlotSidecar};
use crate::backends::office::{tags, OfficePlugin, StructureMode};
use crate::emit::BiStrategy;
use crate::error::{DocError, Result};
use crate::model::SourceToken;
use crate::plugin::FormatPlugin;

use super::{escape_xml_text, escape_xml_text_into, Edit, EntryPayload, pair_map, rewrite_zip, WritebackReport};

/// docx 双语回写：见模块级文档。`pairs` 的 id 与
/// [`crate::emit::to_translation_units`] 同口径（块 `p{页}-b{块序}`、表格格
/// `p{页}-b{块序}-r{行}c{列}`）；未匹配 / 空白译文条目忽略；`pair.source`
/// 携带①侧源文本时写入前校验，不一致跳过并记入报告（宁漏勿错）；失败返回
/// `corrupt`。
pub fn writeback_docx(
    in_path: impl AsRef<Path>,
    pairs: &[crate::emit::TranslationPair],
    strategy: BiStrategy,
    out: impl AsRef<Path>,
) -> crate::error::Result<crate::writeback::WritebackReport> {
    let in_path = in_path.as_ref();
    let out = out.as_ref();

    // 第一遍：docforge 解析（与提取侧 register_defaults 相同的开关装配：
    // include_regions=false / ocr_images=false；structure_mode 显式 Semantic——
    // 回写消费的是 item 块流与旁路槽位表信物，快路径行块不携信物、无法逐位
    // 寻址，零信号文档也必须走结构路径）。单元流取全量：段落单元 + 表格格
    // 单元按文档序交错（格单元由信物拆分寻址格槽位，见模块头对齐口径）。
    let (raw, sidecar, xml) = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse_with_spans(in_path)?;
    let doc = OfficePlugin::default().assemble_into(raw);
    let units = crate::emit::to_translation_units(&doc);
    let map = pair_map(pairs);

    // 直接复用 parse_with_spans 读取的 document.xml，省去二次 open_zip 与 XML 解压。
    let slots = slots_from_sidecar(&units, &sidecar, &xml);
    let body_close = docx_body_close(&xml);

    let mut report = WritebackReport::default();
    // 编辑序列（流式拼接的原料）：写入时原串切片与替换块交替直写——不再
    // 拼第二份完整 XML String。空编辑 = 原串整体直写，与旧「原样回写」字节
    // 等同。
    let edits = match strategy {
        BiStrategy::BilingualInline => apply_inline(&slots, &units, &map, &mut report),
        BiStrategy::TranslationOnly => {
            apply_translation_only(&xml, &slots, &units, &map, &mut report)
        }
        BiStrategy::OriginalPlusAppendix => {
            apply_appendix(&xml, &slots, &units, &map, body_close, &mut report)
        }
    };

    rewrite_zip(
        in_path,
        out,
        &[(
            "word/document.xml".to_string(),
            EntryPayload::Spans { original: &xml, edits },
        )],
    )?;
    Ok(report)
}

/// docx 节交替：按分节符（无节则按分页符）把正文切段，每有命中的原文段后
/// 插入「该段的纯译文段」（新起一页）——PageAlt 在 Word 的最佳近似（rumi
/// 接入方需求 #12；形态对照 epub 侧 `writeback_epub_alternating`，见模块头
/// 「节交替」）。`pairs` 的 id 与 [`writeback_docx`] 同口径（同一单元流，含
/// 表格格单元，无新锚点体系；源校验同款）；全书无命中时输出 = 原包透传；
/// 失败返回 `corrupt`。
///
/// # 切段规则（body 内容字节区间；优先级从高到低）
///
/// 1. 分节边界：pPr 内含 `w:sectPr` 的段落是该节最后一块（切段含它）；
///    body 末尾裸 `w:sectPr` 之前是最后一节（译文插在裸节符之前，原节符仍
///    居末）；
/// 2. 全文仅一节时按分页符细分：段内含 `<w:br w:type="page"/>` 的段落开启
///    新段（整段归入新段——段中分页的粗粒度近似）；
/// 3. 两者皆无 → 单段整体（原文整体 + 分页 + 译文整体，合法退化）。
///
/// 译文段的节保真与分页载体见模块头（分节段靠拷贝节符自带，尾节/退化段前
/// 插独立分页段，均经金测验证重开解析合法）。
pub fn writeback_docx_alternating(
    in_path: impl AsRef<Path>,
    pairs: &[crate::emit::TranslationPair],
    out: impl AsRef<Path>,
) -> crate::error::Result<crate::writeback::WritebackReport> {
    let in_path = in_path.as_ref();
    let out = out.as_ref();

    // A. 与 writeback_docx 同一套解析 + 槽位寻址 + 编辑（锚点体系不变）；策略
    //    固定 TranslationOnly——译文段 = 该段全部命中单元的纯译文渲染。
    let (raw, sidecar, xml) = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse_with_spans(in_path)?;
    let doc = OfficePlugin::default().assemble_into(raw);
    let units = crate::emit::to_translation_units(&doc);
    let map = pair_map(pairs);

    // 直接复用 parse_with_spans 读取的 document.xml，省去二次 open_zip 与 XML 解压。
    let slots = slots_from_sidecar(&units, &sidecar, &xml);
    let mut report = WritebackReport::default();
    let edits = translation_only_edits(&xml, &slots, &units, &map, &mut report);
    if edits.is_empty() {
        // 全书无命中：原包透传（document.xml 也不动，与 epub 交替同口径）
        return rewrite_zip(in_path, out, &[]).map(|_| report);
    }

    // B. 分段（回写侧 XML 层的 body 顶层扫描）+ 逐段装配：原文段字节不动
    //    （原串透传），有命中编辑的段产出一条「段终点插入译文段」的编辑。
    let (content_start, blocks, tail_sectpr) = scan_body_blocks(&xml)?;
    let segs = segments_from_blocks(content_start, &blocks, tail_sectpr);
    let tr_edits = assemble_alternating(&xml, &segs, &edits);
    rewrite_zip(
        in_path,
        out,
        &[(
            "word/document.xml".to_string(),
            EntryPayload::Spans { original: &xml, edits: tr_edits },
        )],
    )?;
    Ok(report)
}

// ---------------------------------------------------------------------------
// 可翻译位（由旁路槽位表按单元信物解析，见 slots_from_sidecar）
// ---------------------------------------------------------------------------

/// 一个「可翻译段落位」：`<w:p>` 的字节 span + 与解析侧同口径的文本 + 原段 pPr。
#[derive(Debug, Clone)]
struct ParaSlot<'a> {
    /// `</w:p>` 结束字节偏移（不含其后内容；BilingualInline 插位）。
    end: usize,
    /// 与解析侧 `extract_para` 同口径的段落文本（借用自 `DocxSlotSidecar`，零克隆）。
    text: &'a str,
    /// 原段 `<w:pPr ...>...</w:pPr>` 原文切片（借用自 `xml`）。
    ppr: Option<&'a str>,
    /// 段内 `w:t` 文本内容的字节 span（借用自 `DocxSlotSidecar`）。
    text_spans: &'a [(usize, usize)],
    /// 段内各 `w:t` 完整元素字节区间（借用自 `DocxSlotSidecar`）。
    wt_spans: &'a [(usize, usize)],
    /// 主导 run 直属 rPr 原文切片（借用自 `xml`）。
    dominant_rpr: Option<&'a str>,
    /// 段内含非文本内联物件（解析侧判据）→ TranslationOnly 保真路径。
    has_non_text_inline: bool,
    /// 段净荷区间（pPr 之后到 `</w:p>` 起符）——快路径整段替换区间。
    inner_content: (usize, usize),
}

/// 一个「表格格位」：`<w:tc>` 的格文本与格内直接子级 `w:p` 段位。
#[derive(Debug, Clone)]
struct CellSlot<'a> {
    /// 格文本（借用自 `DocxSlotSidecar`，零克隆）。
    text: &'a str,
    /// 格内直接子级 `w:p` 段位（文档序；嵌套表内的段落不在其中）。
    paras: Vec<ParaSlot<'a>>,
    /// 格内含嵌套 `w:tbl`。v1 不写此类格（见模块头），格位照常占位保对齐。
    has_nested_table: bool,
}

/// 一个「可翻译位」：正文段落位或表格格位，按文档序与单元流一一配对。
#[derive(Debug, Clone)]
enum Slot<'a> {
    Para(ParaSlot<'a>),
    Cell(CellSlot<'a>),
}

impl<'a> Slot<'a> {
    /// 位文本（文本一致性守卫用；格位 = 格文本，段落位 = 段落文本）。
    fn text(&self) -> &str {
        match self {
            Slot::Para(p) => p.text,
            Slot::Cell(c) => c.text,
        }
    }
}

/// quick-xml 0.42 的 `buffer_position()` 是 `u64`；本模块 span 统一 `usize`。
fn bpos<R: std::io::BufRead>(reader: &Reader<R>) -> usize {
    reader.buffer_position() as usize
}

/// 由单元流 + 解析侧旁路槽位表解析出可翻译位序列（零克隆借用 `sidecar` 与 `xml`）。
fn slots_from_sidecar<'a>(
    units: &[crate::emit::TranslationUnit],
    sidecar: &'a DocxSlotSidecar,
    xml: &'a str,
) -> Vec<Slot<'a>> {
    units
        .iter()
        .map(|unit| {
            unit.source_token
                .and_then(|t| single_slot(sidecar, t))
                .map(|d| materialize_slot(d, xml))
                .unwrap_or_else(empty_para_slot)
        })
        .collect()
}

/// `</w:body>` 起始字节偏移（旧扫描的 body_close 副产品，OriginalPlusAppendix
/// 插位用）。刻意不随解析侧槽位表携带：`extract_sdt_items` 的深度 quirk 会吞
/// 掉 sdt 尾文档的收尾 End 事件，解析循环内的字节位不可靠；这里一次
/// `rfind` 轻量定位，对 quirk 免疫且与旧扫描器取值逐字节同口径（良构文档
/// 恰一处 `</w:body>`；无收尾时同取全文长）。
fn docx_body_close(xml: &str) -> usize {
    xml.rfind("</w:body>").unwrap_or(xml.len())
}

/// 单槽信物 → 槽位（越界 / 非单槽 = None；正常单元恒单槽信物）。
fn single_slot(sidecar: &DocxSlotSidecar, token: SourceToken) -> Option<&DocxSlot> {
    if token.slot_count != 1 {
        return None;
    }
    sidecar.slots.get(token.first_slot as usize)
}

/// 旁路槽位 → 回写位：零克隆借用 `sidecar` 字段与 `xml` 切片。
fn materialize_slot<'a>(slot: &'a DocxSlot, xml: &'a str) -> Slot<'a> {
    match slot {
        DocxSlot::Para(p) => Slot::Para(materialize_para(p, xml)),
        DocxSlot::Cell(c) => Slot::Cell(CellSlot {
            text: &c.text,
            paras: c.paras.iter().map(|p| materialize_para(p, xml)).collect(),
            has_nested_table: c.has_nested_table,
        }),
    }
}

fn materialize_para<'a>(p: &'a crate::backends::office::docx::DocxParaSlot, xml: &'a str) -> ParaSlot<'a> {
    ParaSlot {
        end: p.end,
        text: &p.text,
        ppr: p.ppr.and_then(|(s, e)| xml.get(s..e)),
        text_spans: &p.text_spans,
        wt_spans: &p.wt_spans,
        dominant_rpr: p.dominant_rpr_span.and_then(|(s, e)| xml.get(s..e)),
        has_non_text_inline: p.has_non_text_inline,
        inner_content: p.inner_content,
    }
}

/// 无信物 / 越界单元的落空位：无 span、空文本——守卫必不相等（保守跳过）。
fn empty_para_slot<'a>() -> Slot<'a> {
    Slot::Para(ParaSlot {
        end: 0,
        text: "",
        ppr: None,
        text_spans: &[],
        wt_spans: &[],
        dominant_rpr: None,
        has_non_text_inline: false,
        inner_content: (0, 0),
    })
}

/// 消费整个子树直到与开元素配对的 End 事件（表格等非候选元素的整棵跳过）。
/// 返回子树终点字节偏移（配对闭标签之后；节交替回写的块 span 用）。
fn consume_subtree<R: std::io::BufRead>(reader: &mut Reader<R>) -> Result<usize> {
    let mut buf = Vec::new();
    let mut depth = 1usize;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref _e)) => depth += 1,
            Ok(Event::End(ref _e)) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(bpos(reader));
                }
            }
            Ok(Event::Eof) => return Ok(bpos(reader)),
            Err(e) => return Err(DocError::corrupt(format!("XML subtree scan error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
}

// ---------------------------------------------------------------------------
// 三种策略
// ---------------------------------------------------------------------------

/// 位 × 翻译单元按序配对（文本一致性守卫 + ①源文本校验）+ 译文查找。
/// 返回 (slot 下标, 译文) 列表，文档序；段落位与格位都在其中——
/// OriginalPlusAppendix 由调用方过滤只留段落位（表格不进附录）。
/// 守卫/源校验失败与结构漂移（单元多于位）记入 `report`——只收**有译文**
/// 者（无译文是正常未翻译，不是跳过，见 [`WritebackReport`]）。
fn matched_translations<'a>(
    slots: &[Slot<'_>],
    units: &[crate::emit::TranslationUnit],
    map: &HashMap<&str, (&'a str, Option<&str>)>,
    report: &mut WritebackReport,
) -> Vec<(usize, &'a str)> {
    let mut out = Vec::new();
    let n = slots.len().min(units.len());
    for k in 0..n {
        let unit = &units[k];
        // 译文查找先行：无译文/空白译文 = 正常未翻译，守卫不记报告
        let Some((tr, src_opt)) = map.get(unit.id.as_str()) else {
            continue;
        };
        let tr = tr.trim();
        if tr.is_empty() {
            continue;
        }
        // 双保险：位文本与单元文本必须一致（同一解析器同一文件的确定性保证）
        if slots[k].text().trim() != unit.text.trim() {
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
        out.push((k, tr));
    }
    // 结构漂移兜底（sdt 深度 quirk 等上游特性）：单元多于位 → 尾部单元无位
    // 可写，有译文的记跳过（能对到单元 id 的记 id）
    for unit in units.iter().skip(n) {
        if let Some((tr, _)) = map.get(unit.id.as_str()) {
            if !tr.trim().is_empty() {
                report.skip(unit.id.clone(), "结构限制（无可对应正文位）");
            }
        }
    }
    out
}

/// BilingualInline：在原 `</w:p>` 后插入译文段（复制原段 pPr，译文 run 切
/// 主导 rPr 原字节切片——正文双语对照的译文沿用原文主导样式，主导 run 无
/// rPr 则不带切片，见模块头口径变化）；格位则追在格内最后一个 `w:p` 之后
/// （复制格内首段的 pPr；译段 run 用全新最小 rPr——仅 `w:sz`/`w:szCs` =
/// 18 半点 = 9pt 的固定小字号，不复制原 run 的 rPr，见模块头；含嵌套表的
/// 格 v1 不写，见模块头）。
///
/// 返回编辑序列（流式拼接：原串 + 编辑由 [`EntryPayload::Spans`] 直写，整篇
/// 的第二份 String 不再拼出）；无命中返回空序列（= 原样回写）。
///
/// 段落位 pPr 的唯一改写：剔除节符（[`strip_sectpr`]）。原段是节尾段（pPr
/// 内含 `w:sectPr`，即其节的最后一块）时，verbatim 克隆会把节符复制进译文
/// 段；节符即换页边界（默认 nextPage），双语段之间会多出一页空白（节交替
/// 回写金测否决过的同款缺陷，见模块头「节保真」）。格位分支不剥：节符不落
/// 表格内（`BodyBlock.has_sectpr` 同款口径）。
fn apply_inline(
    slots: &[Slot<'_>],
    units: &[crate::emit::TranslationUnit],
    map: &HashMap<&str, (&str, Option<&str>)>,
    report: &mut WritebackReport,
) -> Vec<Edit> {
    let matched = matched_translations(slots, units, map, report);
    let mut edits: Vec<Edit> = Vec::with_capacity(matched.len());
    for (k, tr) in matched {
        match &slots[k] {
            Slot::Para(p) => {
                let ppr = strip_sectpr(p.ppr.unwrap_or_default());
                let rpr = p.dominant_rpr.unwrap_or_default();
                let mut s = String::with_capacity(ppr.len() + rpr.len() + tr.len() + 64);
                s.push_str("<w:p>");
                s.push_str(&ppr);
                s.push_str("<w:r>");
                s.push_str(rpr);
                s.push_str("<w:t xml:space=\"preserve\">");
                escape_xml_text_into(tr, &mut s);
                s.push_str("</w:t></w:r></w:p>");
                edits.push(Edit::Insert(p.end, s));
                report.written += 1;
            }
            Slot::Cell(c) => {
                if c.has_nested_table {
                    report.skip(units[k].id.clone(), "结构限制（嵌套表格）");
                    continue;
                }
                let Some(last) = c.paras.last() else {
                    report.skip(units[k].id.clone(), "结构限制（格内无段落）");
                    continue;
                };
                let ppr = c.paras[0].ppr.unwrap_or_default();
                let mut s = String::with_capacity(ppr.len() + tr.len() + 128);
                s.push_str("<w:p>");
                s.push_str(ppr);
                s.push_str(
                    "<w:r><w:rPr><w:sz w:val=\"18\"/><w:szCs w:val=\"18\"/></w:rPr>\
                     <w:t xml:space=\"preserve\">",
                );
                escape_xml_text_into(tr, &mut s);
                s.push_str("</w:t></w:r></w:p>");
                edits.push(Edit::Insert(last.end, s));
                report.written += 1;
            }
        }
    }
    edits
}

/// pPr 内节符的字面量形态（[`strip_sectpr`] 剥离用；与 [`W_SECTPR`] 本地
/// 名常量平行——这里要开/闭标签字节形态，单独成常量）。
const SECTPR_OPEN_TAG: &str = "<w:sectPr";
const SECTPR_CLOSE_TAG: &str = "</w:sectPr>";

/// 剔除 pPr 字符串中的节符（[`apply_inline`] 段落位克隆 pPr 的唯一改写）：
/// `<w:sectPr ...>` 到配对 `</w:sectPr>` 的闭区间、自闭合 `<w:sectPr .../>`
/// 都整段剔除，其余字节原样。动机：原段是节尾段（pPr 内含 sectPr = 其节
/// 最后一块）时，克隆节符会让追加的译文段自带换页边界（默认 nextPage）→
/// 双语段之间多出一页空白——节交替回写（`assemble_alternating`）金测分析
/// 否决过的同款缺陷，见模块头「节保真」。
///
/// sectPr 不嵌套 sectPr，开标签后首个闭标签即配对者；`<w:sectPr` 子串定位
/// 不会误命中属性值/文本——良构 XML 里 `<` 必转义为 `&lt;`。病态输入（无
/// `>` 或无配对闭标签；unreachable：pPr 片段来自同一文件的全量 quick-xml
/// 解析成功之后，必为良构片段）保守保留原字节。
fn strip_sectpr(ppr: &str) -> String {
    let mut out = String::with_capacity(ppr.len());
    let mut rest = ppr;
    while let Some(open) = rest.find(SECTPR_OPEN_TAG) {
        // 开标签终点 = 首个 `>`；自闭合 `/>` 到此为止，闭区间吃配对闭标签
        let Some(gt_rel) = rest[open..].find('>') else { break };
        let gt = open + gt_rel;
        let (skip_to, stripped) = if rest[..gt + 1].ends_with("/>") {
            (gt + 1, true)
        } else {
            match rest[gt + 1..].find(SECTPR_CLOSE_TAG) {
                Some(rel) => (gt + 1 + rel + SECTPR_CLOSE_TAG.len(), true),
                None => (0, false), // 无配对闭标签：保守保留原字节
            }
        };
        if !stripped {
            break;
        }
        out.push_str(&rest[..open]);
        rest = &rest[skip_to..];
    }
    out.push_str(rest);
    out
}

/// TranslationOnly：首 `w:t` 文本换译文，其余 `w:t` 文本清空。格位口径：
/// 首个 `w:t` 取译文之外，格内全部直接段落的 `w:t` 一并清空（重解析格文本
/// = 译文，与提取侧格内多段落 join 口径一致）；含嵌套表的格 v1 不写——
/// 清空嵌套表文本会在重解析留下 `,` 展平残留。
/// 简化说明：不删 run 结构（保留书签/字段/格式），只清文本——重解析口径
/// （位文本 = 译文）与「首 run 换文本其余 run 删」等价，但更不易损坏文档。
///
/// 返回编辑序列（流式拼接，见 [`apply_inline`]）：与节交替
/// （[`translation_only_edits`]）共用同一编辑源，此处只做坐标元组的形态
/// 转换，应用语义交由 [`EntryPayload::Spans`] 直写（与
/// [`super::apply_edits`] 同款排序 / 守卫）。
fn apply_translation_only(
    xml: &str,
    slots: &[Slot<'_>],
    units: &[crate::emit::TranslationUnit],
    map: &HashMap<&str, (&str, Option<&str>)>,
    report: &mut WritebackReport,
) -> Vec<Edit> {
    translation_only_edits(xml, slots, units, map, report)
        .into_iter()
        .map(|(s, e, t)| Edit::Replace(s, e, t))
        .collect()
}

/// TranslationOnly 的逐位置编辑（文档坐标字节区间）：段落位走双路径（快
/// 路径 = 无内联物件段落整段净荷替换为「主导 rPr + preserve 合成 `w:t`」
/// 的干净 run，首 run 样式劫持在此根治；保真路径 = 首 `w:t` 换译文、其余
/// 清空——含图/框/域/分页符等物件或净荷区间漂移的段落，物件字节原样）；
/// 格位口径见 [`apply_translation_only`] 文档（含嵌套表的格 / 无文本节点
/// 的位保守跳过——跳过即无编辑，节交替的「命中」判定以此为准）。
/// [`writeback_docx`] 与 [`writeback_docx_alternating`] 共用：后者按分段
/// 区间平移取用同一编辑流，不另写渲染（快路径的净荷替换编辑同样只落单段
/// 内、随段拷贝进译文段）。报告：实际产出编辑的单元计 written，结构跳过
/// 记因。
///
/// 首 `w:t` 写入文本 = 配对期 trim 后的译文；当译文**原文**（map 原始值，
/// trim 之前）首/尾带空白、且其开始标签未带 `xml:space` 属性时，额外产出
/// 一个「改写开始标签补 ` xml:space="preserve"`」的编辑（判据与防御见
/// [`preserve_space_tag_edit`]）——与合成段落的 preserve 口径对齐，防
/// Word 吞空格；标签编辑与文本替换编辑区间相接不重叠，同批一次应用
/// （整篇路径 = [`EntryPayload::Spans`] 直写；节交替平移后同样成立：两个
/// 编辑同落一个 `w:t`，永远被同一分段整体收录或整体丢弃，译文段内经
/// [`splice_spans`] 应用）。
fn translation_only_edits(
    xml: &str,
    slots: &[Slot<'_>],
    units: &[crate::emit::TranslationUnit],
    map: &HashMap<&str, (&str, Option<&str>)>,
    report: &mut WritebackReport,
) -> Vec<(usize, usize, String)> {
    let matched = matched_translations(slots, units, map, report);
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for (k, tr) in matched {
        // 译文原文（map 原始值，配对期 trim 之前）——xml:space 条件补的判据
        let raw_tr = map.get(units[k].id.as_str()).map(|(raw, _)| *raw);
        match &slots[k] {
            Slot::Para(p) => {
                if p.text_spans.is_empty() {
                    // 无文本节点可换（文本全来自 tab/br 占位）：保守跳过
                    report.skip(units[k].id.clone(), "结构限制（无文本节点）");
                    continue;
                }
                let fast = !p.has_non_text_inline
                    && p.wt_spans
                        .iter()
                        .all(|&(s, e)| p.inner_content.0 <= s && e <= p.inner_content.1);
                if fast {
                    let rpr = p.dominant_rpr.unwrap_or_default();
                    let mut s = String::with_capacity(rpr.len() + tr.len() + 56);
                    s.push_str("<w:r>");
                    s.push_str(rpr);
                    s.push_str("<w:t xml:space=\"preserve\">");
                    escape_xml_text_into(tr, &mut s);
                    s.push_str("</w:t></w:r>");
                    edits.push((p.inner_content.0, p.inner_content.1, s));
                } else {
                    let mut it = p.text_spans.iter();
                    let first = it.next().unwrap();
                    edits.push((first.0, first.1, escape_xml_text(tr)));
                    edits.extend(raw_tr.and_then(|raw| preserve_space_tag_edit(xml, first.0, raw)));
                    for span in it {
                        edits.push((span.0, span.1, String::new()));
                    }
                }
                report.written += 1;
            }
            Slot::Cell(c) => {
                if c.has_nested_table {
                    report.skip(units[k].id.clone(), "结构限制（嵌套表格）");
                    continue;
                }
                let mut it = c.paras.iter().flat_map(|p| p.text_spans.iter());
                let Some(first) = it.next() else {
                    // 全格无文本节点（文本全来自 tab/br 占位）：保守跳过
                    report.skip(units[k].id.clone(), "结构限制（无文本节点）");
                    continue;
                };
                edits.push((first.0, first.1, escape_xml_text(tr)));
                edits.extend(raw_tr.and_then(|raw| preserve_space_tag_edit(xml, first.0, raw)));
                for span in it {
                    edits.push((span.0, span.1, String::new()));
                }
                report.written += 1;
            }
        }
    }
    edits
}

/// `xml:space` 条件补（TranslationOnly 首 `w:t` 原地替换，保真小项）：译文
/// 原文首/尾带空白、且该 `w:t` 开始标签未带 `xml:space` 属性时，返回「改写
/// 开始标签补 ` xml:space="preserve"`」的编辑——与合成段落的 preserve 口径
/// 对齐（合成段恒带 preserve；原地路径原来没有，Word 会吞译文边缘空格，
/// 造成排版粘连）。写入文本仍是配对期 trim 后的译文，preserve 同时护住译
/// 文内部的连续空格；两条件不同时满足则不动标签（最小侵入，输出字节零变
/// 化）。返回编辑区间 = 开始标签 `[起符, 文本起点)`，与文本替换编辑
/// `[文本起点, ..)` 相接不重叠。
///
/// 锚定与防御：文本 span 左界即开标签 `>` 之后，向前窗口（256 字节）内最近
/// `<` 必是它的开标签起符——仍校验元素**本地名**为 `t`（默认命名空间 `<t>`、
/// 换前缀 `<word:t>` 放行；防 schema 外 junk 元素错锚，如 `<w:t><w:junk>x`
/// 的 junk 标签，此时保守不加属性）；自闭合 `/>`（有文本 span 时按 schema
/// 不存在，纯防御）与已带 `xml:space`（任意引号/取值形态，子串判定）一律
/// 不动。
fn preserve_space_tag_edit(
    xml: &str,
    text_start: usize,
    raw_tr: &str,
) -> Option<(usize, usize, String)> {
    // (a) 译文原文首/尾有空白（trim 后不等）
    if raw_tr.trim() == raw_tr {
        return None;
    }
    // 开始标签区间 + 名称校验（防错锚）
    let (tag_open, _) = w_t_start_tag_span(xml, text_start)?;
    let tag = &xml[tag_open..text_start];
    let inner = &tag[1..]; // 去掉 `<`
    let qname_end = inner
        .find(|c: char| c == '>' || c == '/' || c.is_whitespace())
        .unwrap_or(inner.len());
    if inner[..qname_end].rsplit(':').next() != Some("t") {
        return None;
    }
    // (b) 已带属性（任意引号形态，子串命中）/ 自闭合：不动标签
    if tag.contains("xml:space") || tag.ends_with("/>") {
        return None;
    }
    // 属性插在收 `>` 之前（顺带收掉既有尾部空白，属性间留一个空格）
    let mut rewritten = String::with_capacity(tag.len() + 22);
    rewritten.push_str(tag[..tag.len() - 1].trim_end());
    rewritten.push_str(" xml:space=\"preserve\">");
    Some((tag_open, text_start, rewritten))
}

/// `w:t` 文本 span 的开始标签区间：span 左界（开标签 `>` 之后）向前找最近
/// 的 `<`（开标签起符——标签内部不含 `<`；`text_start` 本身是 quick-xml
/// 事件边界，必为字符边界）。窗口 256 字节（`w:t` 开标签只有 xml:space 量
/// 级的属性；窗口起点回退到字符边界再切片）；窗口内无 `<`（病态输入）返回
/// None——保守不加标签编辑。
fn w_t_start_tag_span(xml: &str, text_start: usize) -> Option<(usize, usize)> {
    const TAG_WINDOW: usize = 256;
    let mut lo = text_start.saturating_sub(TAG_WINDOW);
    while lo > 0 && !xml.is_char_boundary(lo) {
        lo -= 1;
    }
    let rel = xml[lo..text_start].rfind('<')?;
    Some((lo + rel, text_start))
}

/// OriginalPlusAppendix：正文不动，body 末尾追加「译文」标题段 + 译文段序列。
/// 表格不进附录：格位照常参与配对（消费单元流保对齐），但不产出附录条目，
/// 格文本原样不动。返回编辑序列（流式拼接，见 [`apply_inline`]）：至多一条
/// `</w:body>`（或尾 sectPr）前的插入编辑，无命中返回空序列（= 原样回写）。
fn apply_appendix(
    xml: &str,
    slots: &[Slot<'_>],
    units: &[crate::emit::TranslationUnit],
    map: &HashMap<&str, (&str, Option<&str>)>,
    body_close: usize,
    report: &mut WritebackReport,
) -> Vec<Edit> {
    let matched = matched_translations(slots, units, map, report);
    let mut entries: Vec<&str> = Vec::new();
    for (k, tr) in matched {
        if matches!(slots[k], Slot::Para(_)) {
            entries.push(tr);
        } else {
            // 格译文不进附录（附录只收段落位，正文格原样）：有译文但未写入
            report.skip(units[k].id.clone(), "结构限制（附录不含表格）");
        }
    }
    if entries.is_empty() {
        return Vec::new();
    }
    report.written += entries.len();
    let mut appendix = String::from(
        "<w:p><w:pPr><w:pStyle w:val=\"Heading1\"/></w:pPr>\
         <w:r><w:t>译文</w:t></w:r></w:p>",
    );
    for tr in entries {
        appendix.push_str("<w:p><w:r><w:t xml:space=\"preserve\">");
        escape_xml_text_into(tr, &mut appendix);
        appendix.push_str("</w:t></w:r></w:p>");
    }
    let pos = appendix_insert_pos(xml, body_close);
    vec![Edit::Insert(pos, appendix)]
}

/// 追加位置：body 末尾是 `<w:sectPr>`（尾块）时插在它之前，否则插在 `</w:body>` 前。
/// sectPr 若在最后一段的 pPr 里（节断符），其后必有 `</w:p>` → 落到 `</w:body>` 前。
fn appendix_insert_pos(xml: &str, body_close: usize) -> usize {
    let Some(p) = xml[..body_close].rfind("<w:sectPr") else {
        return body_close;
    };
    let tail = &xml[p..body_close];
    if tail.contains("</w:p>") || tail.contains("</w:tbl>") {
        body_close
    } else {
        p
    }
}

/// 按 (起, 止, 替换文本) 从后往前拼装（按起偏移排序，区间互不重叠）。
/// 流式改造后仅 [`assemble_alternating`] 的译文段局部拼接还在用（段级小件；
/// 整篇的应用已收编进 [`EntryPayload::Spans`] 直写）。
fn splice_spans(xml: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|(s, _, _)| *s);
    let mut out = String::with_capacity(xml.len());
    let mut cursor = 0usize;
    for (s, e, txt) in edits {
        if s < cursor {
            continue; // 区间重叠（不应发生）：保守丢弃后到的
        }
        out.push_str(&xml[cursor..s]);
        out.push_str(&txt);
        cursor = e;
    }
    out.push_str(&xml[cursor..]);
    out
}

// ---------------------------------------------------------------------------
// 节交替回写（分段扫描 + 逐段拼装；PageAlt 在 docx 的最佳近似）
// ---------------------------------------------------------------------------

/// docx 本地名补充（`backends::office::tags` 无 sectPr；本文件分段扫描唯一
/// 使用处）。
const W_SECTPR: &str = "sectPr";

/// 译文段前的独立分页段（`w:br w:type="page"` 硬分页）：尾节/退化段的「译
/// 文新起一页」语义载体（见模块头「节保真」两案取舍）。
const PAGE_BREAK_P: &str = "<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>";

/// 一个 body 直属块（顶层元素）的字节 span 与节/分页标记（分段扫描用）。
struct BodyBlock {
    /// 块起点（开标签 `<`）。
    start: usize,
    /// 块终点（配对闭标签之后）。
    end: usize,
    /// 段落 pPr 内含 `w:sectPr`（该段是其节的最后一块；节符只落在段落 pPr
    /// 里，嵌套表内不存在 sectPr——表格块恒 false）。
    has_sectpr: bool,
    /// 段内含分页 run（`<w:br` + `w:type="page"` 双条件：纯 `<w:br/>` 软换
    /// 行不误报；Word/常见写入器的 br 属性序固定，字节探测不做属性解析）。
    page_break: bool,
}

/// 一个正文分段（[start, end) 字节区间 + 分页语义载体标记）。
struct Segment {
    /// 分段起点（body 内容起点或上一分段的终点——段间隙字节随下一段走）。
    start: usize,
    /// 分段终点：分节段 = 节符段落之后；尾段 = 裸 sectPr 起点（无则最后
    /// 一块之后 / body 内容起点）。
    end: usize,
    /// 段以带 sectPr 的段落收口（分节切的段）：译文段是原段字节拷贝，段内
    /// 自带同一节符——译文节属性逐字节保真（同页向/页眉页脚），前后换页均
    /// 由拷贝节符自带（默认 nextPage），无需任何载体段（见模块头）。
    closed_by_sectpr: bool,
    /// 段以分页段落开启（分页符细分的非首段）：译文段拷贝自带段首分页，
    /// 无需再插分页段（否则译文段首双重分页留空白页）。
    opens_with_page_break: bool,
}

/// 扫描 body 直属子级：返回 (body 内容起点, 顶层块序列, 尾部裸 sectPr 起点)。
/// 与 [`slots_from_sidecar`] 平行的轻扫描——只记块字节 span 与节/分页标记
/// （分段是回写侧 XML 层的事，不依赖解析侧；解析侧不识别 sectPr/分页符）。
/// 顶层 `w:sectPr`（裸节符，OOXML 规定为 body 最后一个子级）记尾、整棵消费、
/// 不记块——其后字节全部走尾部透传。
fn scan_body_blocks(xml: &str) -> Result<(usize, Vec<BodyBlock>, Option<usize>)> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    // 定位 <w:body>（位寻址侧同款前置循环）
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) if e.name().local_name().as_ref() == tags::W_BODY => break,
            Ok(Event::Eof) => return Err(DocError::corrupt("no w:body found")),
            Err(e) => return Err(DocError::corrupt(format!("XML parse error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    buf.clear();

    let content_start = bpos(&reader);
    let mut blocks = Vec::new();
    let mut tail = None;
    loop {
        let pos_before = bpos(&reader);
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                if e.name().local_name().as_ref() == W_SECTPR {
                    tail = Some(pos_before);
                    consume_subtree(&mut reader)?;
                    buf.clear();
                    continue;
                }
                let end = consume_subtree(&mut reader)?;
                let span = &xml[pos_before..end];
                let is_para = e.name().local_name().as_ref() == tags::W_P;
                blocks.push(BodyBlock {
                    start: pos_before,
                    end,
                    has_sectpr: is_para && span.contains("<w:sectPr"),
                    page_break: is_para
                        && span.contains("<w:br")
                        && span.contains("w:type=\"page\""),
                });
            }
            Ok(Event::Empty(ref e)) if e.name().local_name().as_ref() == W_SECTPR => {
                // 自闭合裸节符（无节属性内容的最简形态）
                tail = Some(pos_before);
            }
            Ok(Event::End(ref e)) if e.name().local_name().as_ref() == tags::W_BODY => break,
            Ok(Event::Eof) => break,
            Err(e) => return Err(DocError::corrupt(format!("XML body scan error: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok((content_start, blocks, tail))
}

/// 由顶层块序列装配分段（见 [`writeback_docx_alternating`] 的切段规则）：
/// 优先分节边界（sectPr 段落收段、切段含它），全文仅一节时按分页符细分
/// （含分页符的段落开启新段），两者皆无则整体一段（合法退化）。尾部再补
/// 一个尾段（裸 sectPr 之前的剩余字节；全空文档为零宽段——无编辑无插入，
/// 天然无操作）。裸 sectPr 之后的字节（违规格式）不进任何分段，走尾部透传。
fn segments_from_blocks(
    content_start: usize,
    blocks: &[BodyBlock],
    tail: Option<usize>,
) -> Vec<Segment> {
    let tail_end = tail.unwrap_or_else(|| {
        blocks
            .last()
            .map(|b| b.end)
            .unwrap_or(content_start)
    });
    let mut segs = Vec::new();

    // 1) 分节切段：连续块到带 sectPr 的段落（含它）为一段
    let mut start = content_start;
    let mut cut = false;
    for b in blocks {
        if b.has_sectpr {
            segs.push(Segment {
                start,
                end: b.end,
                closed_by_sectpr: true,
                opens_with_page_break: false,
            });
            start = b.end;
            cut = true;
        }
    }
    if !cut {
        // 2) 全文一节 → 分页符细分：含分页符的段落开启新段（整段归入新段）
        start = content_start;
        for b in blocks {
            if b.page_break {
                segs.push(Segment {
                    start,
                    end: b.start,
                    closed_by_sectpr: false,
                    opens_with_page_break: false,
                });
                start = b.start;
            }
        }
        // 尾段：起点 = 最后一个分页段（若有）→ 段首自带分页；无分页段则 =
        // 退化整段（段首无分页，译文段前插分页段）
        let tail_opens = start != content_start;
        segs.push(Segment {
            start,
            end: tail_end,
            closed_by_sectpr: false,
            opens_with_page_break: tail_opens,
        });
    } else {
        // 3) 分节形态的尾段：段首无分页（前段节符负责它自己的换页），译文
        //    段前插分页段；终点 = 裸 sectPr 起点（原节符仍居末）
        segs.push(Segment {
            start,
            end: tail_end,
            closed_by_sectpr: false,
            opens_with_page_break: false,
        });
    }
    segs
}

/// 逐段装配：原文段字节原样透传（只插入不修改），有命中编辑的段产出一条
/// 「段终点插入译文段」的编辑（返回序列由 [`EntryPayload::Spans`] 直写）；
/// 无命中段不插（避免原样页翻两遍）。编辑只落在单个块内、结构性不跨段；
/// 越界编辑保守丢弃。分页语义载体见模块头与 [`Segment`] 字段文档。
///
/// 与旧「整篇拼串」的逐字节等同性：分段在 `[content_start, tail_end)` 上
/// 连续升序（[`segments_from_blocks`] 的装配规则保证），故「原串透传 + 按
/// 段终点升序插入」复原出完全相同的字节序——段间隙与原文段来自原串切片、
/// 插入段按段序排列（同点插入由稳定排序保持次序），尾部透传一致。译文段
/// 本体仍是段级小件局部拼接（[`splice_spans`]：原段子串 + 平移后的编辑），
/// 整篇长度的第二份 String 不再存在。
fn assemble_alternating(
    xml: &str,
    segs: &[Segment],
    edits: &[(usize, usize, String)],
) -> Vec<Edit> {
    let mut out: Vec<Edit> = Vec::new();
    for seg in segs {
        // 本段的编辑平移到段内坐标
        let own: Vec<(usize, usize, String)> = edits
            .iter()
            .filter(|(s, e, _)| *s >= seg.start && *e <= seg.end)
            .map(|(s, e, t)| (s - seg.start, e - seg.start, t.clone()))
            .collect();
        if own.is_empty() {
            continue; // 无命中段不插译文段
        }
        let tr = splice_spans(&xml[seg.start..seg.end], own);
        let payload = if seg.closed_by_sectpr || seg.opens_with_page_break {
            // 译文段是原段字节拷贝：段内自带的节符段落 / 段首分页段落提供
            // 换页与节属性保真，无需载体段（见模块头「节保真」两案取舍）
            tr
        } else {
            // 尾节/退化段：无自带分页可拷，译文段前插独立分页段新起一页；
            // 译文随下一节属性——body 裸 sectPr 的属性即本节原属性，保真等
            // 价（译文之后追加节符拷贝段会得到「原译同节连排 + 末尾空节」
            // 两个缺陷，见模块头）
            format!("{PAGE_BREAK_P}{tr}")
        };
        out.push(Edit::Insert(seg.end, payload));
    }
    out
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "docx_tests.rs"]
mod tests;
