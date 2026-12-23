// 吸收自 docparser-core 0.2.1（MIT OR Apache-2.0，crates.io 存档），见 THIRD_PARTY_NOTICES.md。
// docforge 改动：① Image 块渲染 [image] 占位；② feature `json` 下 to_json/
// to_json_pretty；③ 新增 to_translation_units（翻译友好输出，docparse-plan §9）；
// ④ 新增 to_rag_chunks（RAG 检索分块，docparse-plan §13 M4）；
// ⑤ 新增双语回写（BiStrategy + to_bilingual_markdown[_with]，翻译闭环①）；
// ⑥ 表格进翻译流：Table 块按单元格展开（`-r{行}c{列}` 锚点 + header 表头
//    标志），双语回写按译后网格渲染；
// ⑦ TranslationUnit 新增 source_token（块信物透传：段落单元原样复制、格单元
//    按候选格拆分单槽——docx 回写旁路槽位表寻址用，非 docx 恒 None）。
//! 输出目标：text / markdown / JSON（feature `json`）/ 翻译单元
//!（`to_translation_units`，翻译管线的工作单元与回写锚点）/ RAG 检索块
//!（`to_rag_chunks`，向量化/检索管线的工作单元）/ 双语回写
//!（`to_bilingual_markdown`，按锚点把译文写回 Markdown）。

use crate::model::{BlockKind, BlockSource, Document, SourceToken};

/// 纯文本：逐页 text，页间空行分隔。
pub fn to_text(doc: &Document) -> String {
    doc.pages
        .iter()
        .filter(|p| !p.text.trim().is_empty())
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// JSON（紧凑）。feature `json`；等价 `serde_json::to_string`，提供统一出口。
#[cfg(feature = "json")]
pub fn to_json(doc: &Document) -> String {
    serde_json::to_string(doc).expect("Document 序列化不失败")
}

/// JSON（缩进美化）。
#[cfg(feature = "json")]
pub fn to_json_pretty(doc: &Document) -> String {
    serde_json::to_string_pretty(doc).expect("Document 序列化不失败")
}

/// Markdown 表格格转义：裸 `|` 会撕裂表格结构（原文渲染与译文注入统一走这里，
/// 译文里出现竖线时网格不被冲垮）。
fn escape_md_cell(s: &str) -> String {
    s.replace('|', "\\|")
}

fn push_md_cell_escaped(out: &mut String, s: &str) {
    if !s.as_bytes().contains(&b'|') {
        out.push_str(s);
        return;
    }
    let mut start = 0usize;
    for (i, &b) in s.as_bytes().iter().enumerate() {
        if b == b'|' {
            out.push_str(&s[start..i]);
            out.push_str("\\|");
            start = i + 1;
        }
    }
    out.push_str(&s[start..]);
}

fn table_md(rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let cap: usize = rows
        .iter()
        .map(|r| r.iter().map(|c| c.len() + 3).sum::<usize>() + 4)
        .sum::<usize>()
        + width * 6
        + 4;
    let mut out = String::with_capacity(cap);
    // 表头行
    out.push('|');
    for c in 0..width {
        out.push(' ');
        if let Some(s) = rows[0].get(c) {
            push_md_cell_escaped(&mut out, s);
        }
        out.push_str(" |");
    }
    // 分隔行
    out.push_str("\n|");
    for _ in 0..width {
        out.push_str(" --- |");
    }
    // 数据行
    for r in &rows[1..] {
        out.push_str("\n|");
        for c in 0..width {
            out.push(' ');
            if let Some(s) = r.get(c) {
                push_md_cell_escaped(&mut out, s);
            }
            out.push_str(" |");
        }
    }
    out
}

/// 按已就绪（已转义）的单元格网格渲染 Markdown 表格：补齐短行、首行 +
/// 分隔行。双语回写的译后网格共用。
fn table_rows_md(rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let cap: usize = rows
        .iter()
        .map(|r| r.iter().map(|c| c.len() + 3).sum::<usize>() + 4)
        .sum::<usize>()
        + width * 6
        + 4;
    let mut out = String::with_capacity(cap);
    out.push('|');
    for c in 0..width {
        out.push(' ');
        if let Some(s) = rows[0].get(c) {
            out.push_str(s);
        }
        out.push_str(" |");
    }
    out.push_str("\n|");
    for _ in 0..width {
        out.push_str(" --- |");
    }
    for r in &rows[1..] {
        out.push_str("\n|");
        for c in 0..width {
            out.push(' ');
            if let Some(s) = r.get(c) {
                out.push_str(s);
            }
            out.push_str(" |");
        }
    }
    out
}

fn block_md(b: &crate::model::Block) -> String {
    match b.kind {
        BlockKind::Heading => {
            let lvl = (b.level.unwrap_or(1) as usize).clamp(1, 6);
            format!("{} {}", "#".repeat(lvl), b.content)
        }
        BlockKind::List => {
            let prefix = if b.ordered.unwrap_or(false) {
                "1."
            } else {
                "-"
            };
            b.content
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| format!("{prefix} {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
        BlockKind::Code => format!(
            "```{}\n{}\n```",
            b.lang.as_deref().unwrap_or(""),
            b.content
        ),
        BlockKind::Table => b
            .table
            .as_ref()
            .map(|t| table_md(&t.rows))
            .unwrap_or_default(),
        BlockKind::Quote => b
            .content
            .lines()
            .map(|l| format!("> {l}"))
            .collect::<Vec<_>>()
            .join("\n"),
        BlockKind::Image => {
            // 图片块：占位 + 已有 OCR 文本则附注
            match b.content.is_empty() {
                true => "[image]".to_string(),
                false => format!("[image] {}", b.content),
            }
        }
        _ => b.content.clone(),
    }
}

/// Markdown：按块渲染（表格 → Markdown 表格）。
///
/// 相邻同类型列表块（如 HTML 的 `<li>` 逐条产出）合并为一个列表，避免中间插空行
/// 被渲染成多个「松散列表」；跨页不合并。
pub fn to_markdown(doc: &Document) -> String {
    let mut out: Vec<String> = Vec::new();
    for page in &doc.pages {
        let mut prev_list: Option<bool> = None;
        for b in page
            .blocks
            .iter()
            // Image 块 content 可为空（未 OCR）但仍渲染占位符
            .filter(|b| !b.content.is_empty() || b.table.is_some() || b.kind == BlockKind::Image)
        {
            let rendered = block_md(b);
            if rendered.is_empty() {
                continue;
            }
            if b.kind == BlockKind::List {
                let ordered = b.ordered.unwrap_or(false);
                if prev_list == Some(ordered) {
                    if let Some(last) = out.last_mut() {
                        last.push('\n');
                        last.push_str(&rendered);
                    }
                    continue;
                }
                prev_list = Some(ordered);
            } else {
                prev_list = None;
            }
            out.push(rendered);
        }
    }
    out.join("\n\n")
}

/// GitHub-Flavored Markdown（GFM）渲染：比基础 [`to_markdown`] 更严谨，面向 LLM/RAG 与 OKF。
///
/// 增强点：
/// - 表格单元格转义 `|` 并将内部换行转为 `<br>`（防止多行单元格撕裂 GFM 表）；
/// - 代码块围栏按内容内最大反引号连续长度动态升高（防嵌套 ```` ``` ```` 破坏代码块）；
/// - 独立显示公式（`$$...$$`）按 GFM 块级公式规范换行输出；
/// - `BlockKind::Note`（脚注/批注/备注）收集为文末 GFM 脚注 `[^n]`，不打断正文阅读流；
/// - `BlockKind::Image` 携带 `meta["alt"]` 与 OCR 文本（在 OKF 模式下由 [`to_gfm_with_assets`]
///   自动挂接相对 `assets/` 图片链接）。
pub fn to_gfm(doc: &Document) -> String {
    to_gfm_with_assets(doc, &[])
}

fn escape_gfm_cell(s: &str) -> String {
    let bytes = s.as_bytes();
    if !bytes.iter().any(|&b| matches!(b, b'|' | b'\r' | b'\n')) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 8);
    let mut i = 0usize;
    let mut start = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'|' => {
                out.push_str(&s[start..i]);
                out.push_str("\\|");
                i += 1;
                start = i;
            }
            b'\r' => {
                out.push_str(&s[start..i]);
                out.push_str("<br>");
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                start = i;
            }
            b'\n' => {
                out.push_str(&s[start..i]);
                out.push_str("<br>");
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(&s[start..]);
    out
}

fn gfm_code_fence(lang: Option<&str>, content: &str) -> String {
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for b in content.bytes() {
        if b == b'`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat((max_run + 1).max(3));
    let lang = lang.unwrap_or_default().trim();
    format!("{fence}{lang}\n{content}\n{fence}")
}

fn gfm_display_math(s: &str) -> Option<String> {
    let t = s.trim();
    if t.len() > 4 && t.starts_with("$$") && t.ends_with("$$") {
        let inner = t[2..t.len() - 2].trim();
        if !inner.is_empty() && !inner.contains("$$") {
            return Some(format!("$$\n{inner}\n$$"));
        }
    }
    None
}

fn gfm_asset_href(asset_path: &str) -> String {
    let encoded = crate::okf::encode_uri_component(asset_path);
    if encoded.starts_with("./")
        || encoded.starts_with("../")
        || encoded.starts_with('/')
        || encoded.contains("://")
    {
        encoded
    } else {
        format!("./{encoded}")
    }
}

/// 供 [`to_gfm`]、CLI 落盘与 [`crate::okf::to_okf_concept`] 共用的 GFM 渲染核心。
/// `page_assets[p]` 为第 `p` 页提取出的相对图片资产路径列表（空切片表示无落盘资产；
/// 正文渲染自动规范为显式相对路径 `./assets/...`，兼容普通 Markdown 编辑器与 OKF v0.3 §6）。
pub fn to_gfm_with_assets(doc: &Document, page_assets: &[Vec<String>]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut footnotes: Vec<String> = Vec::new();

    for (p_idx, page) in doc.pages.iter().enumerate() {
        let mut prev_list: Option<bool> = None;
        let assets = page_assets.get(p_idx).map(|v| v.as_slice()).unwrap_or(&[]);
        let mut asset_cursor = 0usize;
        let mut image_cursor = 0usize;
        let single_image_page =
            page.blocks.len() == 1 && page.blocks[0].kind == BlockKind::Image;

        for b in page
            .blocks
            .iter()
            .filter(|b| !b.content.is_empty() || b.table.is_some() || b.kind == BlockKind::Image)
        {
            if b.kind == BlockKind::Note {
                prev_list = None;
                let text = b.content.trim();
                if !text.is_empty() {
                    let region = b.meta.get("region").and_then(|v| match v {
                        crate::model::MetaValue::Str(s) => Some(s.as_str()),
                        _ => None,
                    });
                    let idx = footnotes.len() + 1;
                    let note_line = match region {
                        Some(r) => format!("[^{idx}]: [{r}] {}", text.replace('\n', " ")),
                        None => format!("[^{idx}]: {}", text.replace('\n', " ")),
                    };
                    footnotes.push(note_line);
                }
                continue;
            }

            let rendered = match b.kind {
                BlockKind::Heading => {
                    let lvl = (b.level.unwrap_or(1) as usize).clamp(1, 6);
                    format!("{} {}", "#".repeat(lvl), b.content.trim())
                }
                BlockKind::List => {
                    let prefix = if b.ordered.unwrap_or(false) { "1." } else { "-" };
                    b.content
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(|l| format!("{prefix} {}", l.trim()))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
                BlockKind::Code => gfm_code_fence(b.lang.as_deref(), &b.content),
                BlockKind::Table => b
                    .table
                    .as_ref()
                    .map(|t| {
                        let escaped: Vec<Vec<String>> = t
                            .rows
                            .iter()
                            .map(|r| r.iter().map(|c| escape_gfm_cell(c)).collect())
                            .collect();
                        table_rows_md(&escaped)
                    })
                    .unwrap_or_default(),
                BlockKind::Quote => b
                    .content
                    .lines()
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                BlockKind::Image => {
                    let alt = b
                        .meta
                        .get("alt")
                        .and_then(|v| match v {
                            crate::model::MetaValue::Str(s) => Some(s.trim()),
                            _ => None,
                        })
                        .unwrap_or("");
                    let img_ocr = page
                        .images
                        .get(image_cursor)
                        .and_then(|im| im.ocr_text.as_deref())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    image_cursor += 1;
                    let ocr_body = if !b.content.trim().is_empty() {
                        Some(b.content.trim())
                    } else {
                        img_ocr
                    };

                    if let Some(asset_path) = assets.get(asset_cursor) {
                        asset_cursor += 1;
                        let label = if alt.is_empty() { "image" } else { alt };
                        let href = gfm_asset_href(asset_path);
                        let img_md = format!("![{label}]({href})");
                        match ocr_body {
                            None => img_md,
                            Some(txt) if single_image_page => format!("{img_md}\n\n{txt}"),
                            Some(txt) => {
                                format!("{img_md}\n\n> {}", txt.replace('\n', "\n> "))
                            }
                        }
                    } else if let Some(txt) = ocr_body {
                        if single_image_page && alt.is_empty() {
                            txt.to_string()
                        } else if !alt.is_empty() {
                            format!("[image: {alt}] {txt}")
                        } else {
                            format!("[image] {txt}")
                        }
                    } else if !alt.is_empty() {
                        format!("[image: {alt}]")
                    } else {
                        "[image]".to_string()
                    }
                }
                BlockKind::Paragraph => {
                    gfm_display_math(&b.content).unwrap_or_else(|| b.content.clone())
                }
                _ => b.content.clone(),
            };

            if rendered.is_empty() {
                continue;
            }
            if b.kind == BlockKind::List {
                let ordered = b.ordered.unwrap_or(false);
                if prev_list == Some(ordered) {
                    if let Some(last) = out.last_mut() {
                        last.push('\n');
                        last.push_str(&rendered);
                    }
                    continue;
                }
                prev_list = Some(ordered);
            } else {
                prev_list = None;
            }
            out.push(rendered);
        }

        // 本页未对应到 Image 块的剩余落盘图片（如 PDF keep_raster_pages / FB2 / XLSX 图）
        while asset_cursor < assets.len() {
            let asset_path = &assets[asset_cursor];
            let href = gfm_asset_href(asset_path);
            out.push(format!(
                "![Page {} image {}]({href})",
                p_idx + 1,
                asset_cursor + 1
            ));
            asset_cursor += 1;
        }
    }

    if !footnotes.is_empty() {
        out.push(footnotes.join("\n"));
    }
    out.join("\n\n")
}

// ---------------------------------------------------------------------------
// 翻译友好输出（docparse-plan §9）：段落级工作单元，带稳定 ID 与章节上下文
// ---------------------------------------------------------------------------

/// 翻译单元：翻译管线的工作单元。`id` 是回写锚点（译后按 id 对齐双语）。
#[derive(Debug, Clone, PartialEq)]
pub struct TranslationUnit {
    /// 稳定 ID：块单元 `p{页号}-b{块序}`（页号取 Page.name，无名为页序）；
    /// Table 展开的格单元 `p{页号}-b{块序}-r{行}c{列}`（见
    /// [`to_translation_units_with`]）
    pub id: String,
    pub page: Option<String>,
    /// 单元种类（翻译通常只处理 Heading/Paragraph/Quote/List）
    pub kind: BlockKind,
    pub text: String,
    /// 文本来源：TextLayer（零失真）/ Ocr（识别，看 confidence）/ Native
    pub source: BlockSource,
    pub confidence: Option<f32>,
    pub lang: Option<String>,
    /// 最近的上游 Heading 文本（章节上下文，供术语一致性；无则 None）
    pub chapter: Option<String>,
    /// 表头单元格（Table 块展开且行号 < `TableData.header_rows`）；非表格单元
    /// 恒 false。消费者可按此跳过表头翻译。
    pub header: bool,
    /// 跨页重复的页眉/页脚类内容（`Block.meta["running"]` 的事实复制，检测
    /// 见 `plugins::running_detect`）：同文本以近同位置出现在 ≥3 个不同页上。
    /// 消费者可跳过送译或按文本键合并翻一次；**单元照发**（锚点契约不动）。
    /// 表格格单元继承所在块的标志（表格自身跨页重复罕见，继承无害）。
    pub running: bool,
    /// 不透明源信物（[`SourceToken`]，从所在块复制/拆分）：格式后端旁路槽位
    /// 表区间，回写器据此把单元寻址回字节位（docx 专属；非 docx 恒 None）。
    /// 段落类单元 = 所在块信物（单槽）；表格格单元 = 块信物按**候选格**（非空）
    /// 拆分的单槽区间——发号序与单元展开序同为行主序文档序，天然对齐。
    pub source_token: Option<SourceToken>,
}

impl TranslationUnit {
    /// 是否为 OCR 识别文本（翻译前可按置信度决定人工复核）。
    pub fn is_ocr(&self) -> bool {
        self.source == BlockSource::Ocr
    }

    /// 单元文本是否含可翻译的自然语言（[`has_translatable_text`] 的便捷
    /// 委托）——翻译管线送译前的防幻觉过滤：`220V` / `-10 to 50 C` 这类
    /// 纯数字/单位文本送引擎只会得到 "220V 电话" 式幻觉，不是漏翻。
    pub fn has_translatable_text(&self) -> bool {
        has_translatable_text(&self.text)
    }
}

/// 译文对：id 锚点 + 译文 + 可选的**①侧源文本**（自校验锚点）。
///
/// 回写管线两处解析（① 消费者提取译文依据 / ④ 回写器重解析建立块序）
/// 之间文件可能被修改——位置锚点在新文件里会指向**别的文本**，而回写器
/// 内部的"槽位 ↔ 单元"守卫两侧都来自 ④，拦不住这种漂移（静默错位写，
/// 回写族的最恶劣故障模式）。`source: Some` 把 ① 侧源文本随译文带上：
/// 回写器写入前校验它与当前（④）文本逐字一致，不一致跳过该单元并在
/// `WritebackReport` 记因（宁漏勿错）。
///
/// `None` = 信任锚点（现行为）；`(id, 译文)` 二元组 `From` 即此形态，
/// `(id, 源文本, 译文)` 三元组 `From` 为带校验形态。
#[derive(Debug, Clone, PartialEq)]
pub struct TranslationPair {
    /// [`TranslationUnit::id`]（回写锚点）。
    pub id: String,
    /// 译文（空白视为未提供，与回写既有口径一致）。
    pub translation: String,
    /// 提取译文时依据的源文本（① 侧）；`None` = 不校验。
    pub source: Option<String>,
}

impl From<(String, String)> for TranslationPair {
    fn from((id, translation): (String, String)) -> Self {
        TranslationPair { id, translation, source: None }
    }
}

impl From<(String, String, String)> for TranslationPair {
    /// `(id, 源文本, 译文)`——带源校验的形态。
    fn from((id, source, translation): (String, String, String)) -> Self {
        TranslationPair { id, translation, source: Some(source) }
    }
}

/// 文本是否含**可翻译的自然语言**（事实谓词；策略归消费者）。
///
/// 这是三级"什么值得翻译"判据的第三级事实：块类白名单（[`is_translatable`]）
/// → 噪声块（`min_chars`）→ **语言性**（本谓词）。判定规则（保守偏向）：
///
/// - 任一**非 ASCII 字母**（CJK / 西里尔等）→ `true`（几乎必是自然语言）；
/// - 存在 **≥3 连续 ASCII 字母**的词 → `true`（"hello"、"Version 2 released"；
///   "mod"/"err" 这类短代码词会被判 true——**宁多送不漏翻**：漏翻=永远不翻，
///   多送=最坏一次幻觉，且消费者可再过滤）；
/// - 其余 → `false`：纯数字/符号/短单位串——`220`、`220V`、`1.2.3`、`v2.0`、
///   `±5%`、`-10 to 50 C`（连接词/单位均 ≤2 字母）、`50 Hz`、`5V2A`、
///   `2024-01-01`、`#FF00AA`。非字母符号（`℃` 等）不触发 true。
///
/// **只判事实，不做策略**：跳过送译还是仍送（如医疗场景 "50 mg"→"50 毫克"
/// 的单位本地化）由消费者决定；本谓词也不改变 [`to_translation_units`]
/// 的输出——单元照发（锚点契约不动），消费者按谓词过滤送译清单即可，
/// 回写侧"未命中 = 原样"天然组合。rumi docmt 的送译前过滤建议直接复用，
/// 避免双侧正则口径漂移。
pub fn has_translatable_text(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    // 非 ASCII 字母（CJK/西里尔/带变音符拉丁等）一票判定
    if t.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
        return true;
    }
    // 逐个极大 ASCII 字母 run：出现 ≥3 连字母即视为自然语言词
    let mut run = 0usize;
    for c in t.chars() {
        if c.is_ascii_alphabetic() {
            run += 1;
            if run >= 3 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    // 无任何 ≥3 字母 run：纯数字/符号/短单位串（阈值 3 由实测痛点样本定：
    // "-10 to 50 C" 的连接词 to=2、单位 V/Hz/C ≤2 都必须判 false）
    false
}

/// 可翻译块白名单：Heading / Paragraph / Quote / List（Code/Note 等结构性
/// 内容不进翻译流）。
///
/// **Table 不在本谓词——刻意不翻转**：块级 `content` 只是表头摘要，且六个
/// 回写器（`writeback/*`）以内联复刻的本谓词做「第 k 单元 ↔ 第 k XML 位」
/// 对齐，翻转会让提取侧单元流与回写侧位置序立即失控。语义等价承载：表格经
/// [`to_translation_units`] 按单元格展开，单元 `kind = BlockKind::Table`
/// 标识、`header` 标识表头行，外部消费者据此识别与过滤。
pub fn is_translatable(kind: BlockKind) -> bool {
    matches!(kind, BlockKind::Heading | BlockKind::Paragraph | BlockKind::Quote | BlockKind::List)
}

/// [`to_translation_units`] 的默认最小字符数（提取与回写两侧共用同一口径）。
const DEFAULT_TRANSLATION_MIN_CHARS: usize = 2;

/// 块的跨页重复事实：`Block.meta["running"] = Bool(true)`（检测见
/// `plugins::running_detect`）。只认显式 `Bool(true)`，其余取值（含缺键）
/// 一律 false。
fn block_running(b: &crate::model::Block) -> bool {
    matches!(
        b.meta.get("running"),
        Some(crate::model::MetaValue::Bool(true))
    )
}

/// 提取/回写两侧共用的块锚点：`p{页名}-b{块序}`。单点定义，消除两处
/// format! 的口径漂移——锚点对不上译文就写不回。
fn translation_id(page_name: &str, b_idx: usize) -> String {
    format!("p{page_name}-b{b_idx}")
}

/// 提取/回写两侧共用的单元格锚点：`p{页名}-b{块序}-r{行}c{列}`（如
/// `p0-b2-r1c3`）。与 [`translation_id`] 并列单点定义——id 是回写锚点，
/// 绝不允许两处 format! 口径漂移。与块锚点字符串形态不同（`p0-b2` 与
/// `p0-b2-r1c3`），天然不冲突。
fn translation_cell_id(page_name: &str, b_idx: usize, r: usize, c: usize) -> String {
    format!("p{page_name}-b{b_idx}-r{r}c{c}")
}

/// 提取/回写两侧共用的候选判定：可翻译白名单 + 非空白 + 达到 min_chars。
/// 直接复用 [`is_translatable`]；回写侧用同一谓词，保证「哪些块拥有锚点」
/// 两侧完全一致（id 对得上）。
fn translation_candidate(b: &crate::model::Block, min_chars: usize) -> bool {
    is_translatable(b.kind)
        && !b.content.trim().is_empty()
        && b.content.chars().count() >= min_chars
}

/// 提取翻译单元：按文档序遍历块，白名单 + 最小字符数过滤；Table 块按
/// 单元格展开进流（锚点 `p{页}-b{块序}-r{行}c{列}`，见
/// [`to_translation_units_with`]）。
///
/// `min_chars` 过滤超短块（默认 2：滤掉单字符噪声，保留绝大多数实词句）。
/// 章节上下文 = 该块之前最近的 Heading 块文本（跨页不追踪）。
pub fn to_translation_units(doc: &Document) -> Vec<TranslationUnit> {
    to_translation_units_with(doc, DEFAULT_TRANSLATION_MIN_CHARS)
}

/// [`to_translation_units`] 带自定义最小字符数。
///
/// **表格单元格不受 `min_chars` 约束**：`cell.trim()` 非空即收（阈值恒 1）。
/// 单字符格（是/否、单位 V/A、币种符号）是表格常态，min_chars=2 会把参数表
/// 洗成空壳；数字/纯符号格翻译引擎自然原样返回，无害。表头行（行号 <
/// `TableData.header_rows`）的单元 `header = true`，消费者可按此跳过表头
/// 翻译；单元 `kind = BlockKind::Table`，外部消费者据此识别单元格单元。
pub fn to_translation_units_with(doc: &Document, min_chars: usize) -> Vec<TranslationUnit> {
    let mut out = Vec::new();
    for (p_idx, page) in doc.pages.iter().enumerate() {
        let page_name = page
            .name
            .clone()
            .unwrap_or_else(|| p_idx.to_string());
        let mut chapter: Option<String> = None;
        for (b_idx, b) in page.blocks.iter().enumerate() {
            if b.kind == BlockKind::Heading {
                chapter = Some(b.content.clone());
            }
            // 表格块按单元格展开进翻译流（此前表格文本完全不进翻译流——
            // rumi 等「整份文档翻译」消费者拿不到参数表/对照表/数据字典）。
            // 无 rows 结构的 Table 块防御性跳过（理论不出现：各解析后端
            // 产 Table 块必带 table）。
            if b.kind == BlockKind::Table {
                let Some(t) = b.table.as_ref() else {
                    continue;
                };
                // 格单元的信物拆分计数：第 j 个候选格（非空）领块信物的第 j 槽
                //（发号侧格槽位同为行主序文档序、只发非空格，两侧天然对齐；
                // debug_assert 钉死计数一致，防发号↔展开漂移）
                let mut cell_j: usize = 0;
                for (r, row) in t.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        let text = cell.trim();
                        if text.is_empty() {
                            continue; // 空格不发单元（合并格/留白格常态）
                        }
                        let cell_token = b.source_token.map(|t| {
                            debug_assert!(
                                (cell_j as u32) < u32::from(t.slot_count),
                                "格单元数超出来源信物槽位区间（发号↔展开漂移）"
                            );
                            SourceToken {
                                first_slot: t.first_slot + cell_j as u32,
                                slot_count: 1,
                            }
                        });
                        cell_j += 1;
                        out.push(TranslationUnit {
                            id: translation_cell_id(&page_name, b_idx, r, c),
                            page: Some(page_name.clone()),
                            kind: BlockKind::Table,
                            text: text.to_string(),
                            source: b.source,
                            confidence: b.confidence,
                            lang: b.lang.clone(),
                            chapter: chapter.clone(),
                            header: r < t.header_rows,
                            running: block_running(b),
                            source_token: cell_token,
                        });
                    }
                }
                continue;
            }
            if !translation_candidate(b, min_chars) {
                continue;
            }
            out.push(TranslationUnit {
                id: translation_id(&page_name, b_idx),
                page: Some(page_name.clone()),
                kind: b.kind,
                text: b.content.clone(),
                source: b.source,
                confidence: b.confidence,
                lang: b.lang.clone(),
                chapter: chapter.clone(),
                header: false,
                running: block_running(b),
                source_token: b.source_token,
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 双语回写（翻译闭环 ①）：按 TranslationUnit.id 锚点把译文写回 Markdown
// ---------------------------------------------------------------------------

/// 双语回写策略（Markdown 形态；docx/epub 回写器共用同一套语义）。
///
/// 三种策略共用 [`to_translation_units`] 的锚点与过滤口径（页×块序、
/// [`is_translatable`] 白名单、min_chars 2；Table 块另发单元格锚点
/// `p{页}-b{块序}-r{行}c{列}`）：只有提取侧会发锚点的块/格才可能被译文
/// 命中；无译文的块一律保留原文；未匹配的译文 id 忽略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BiStrategy {
    /// 原/译同段交错（原文块后紧跟译文块）——阅读对照形态。
    ///
    /// 译文与原文之间不空行（`\n` 直连，Markdown 渲染为同段软换行）：对照
    /// 紧凑是双语对照读物的主流形态。em 级弱化（斜体标译文）刻意不做——
    /// Markdown 形态保持纯文本，译文不借用原文的强调语义。
    #[default]
    BilingualInline,
    /// 仅译文（替换原文块文本）。
    TranslationOnly,
    /// 原文完整 + 文末追加全部译文附录（按 chapter 分组）。
    OriginalPlusAppendix,
}

/// 译文块的 Markdown 形态：Heading 保持同级标题（层级沿用原块），其余一律
/// 纯文本——译文即正文，不加列表/引用前缀（translator 翻的就是块 content
/// 原文，回写按文本对文本）。首尾空白裁剪：翻译端常见的尾换行不破坏
/// 「不空行」的对照形态。
fn translation_md(b: &crate::model::Block, translation: &str) -> String {
    match b.kind {
        BlockKind::Heading => {
            let lvl = (b.level.unwrap_or(1) as usize).clamp(1, 6);
            format!("{} {}", "#".repeat(lvl), translation.trim())
        }
        _ => translation.trim().to_string(),
    }
}

/// 双语 Markdown 回写：`pairs` 的 id 对应 [`to_translation_units`] 的 id
/// 锚点（`p{页}-b{块序}`）；无译文的块按策略保留原文。未匹配的译文 id 忽略。
/// 默认 [`BiStrategy::BilingualInline`]；见 [`to_bilingual_markdown_with`]。
pub fn to_bilingual_markdown(doc: &Document, pairs: &[TranslationPair]) -> String {
    to_bilingual_markdown_with(doc, pairs, BiStrategy::default())
}

/// [`to_bilingual_markdown`] 带策略。
///
/// 遍历与过滤口径与 [`to_translation_units`] 完全一致（页×块序；
/// [`is_translatable`] 白名单 + 非空白 + min_chars 2）——提取/回写两侧共用
/// 同一锚点函数与同一候选谓词，id 不会漂移。非翻译块（Code/Table/Image 等）
/// 原样按块渲染保留。
///
/// 各策略形态：
///
/// - [`BiStrategy::BilingualInline`]：原文渲染后 `\n` 直连译文（不空行，
///   同段对照）；Heading 译文保持同级标题；Table 按格对照（格内
///   `原文<br>译文`，Markdown 表格内换行本就用 `<br>`）；
/// - [`BiStrategy::TranslationOnly`]：译文整体替换原块文本（Heading 保持
///   层级，其余纯文本）；Table 全命中格替换为译文；
/// - [`BiStrategy::OriginalPlusAppendix`]：正文为 [`to_markdown`] 完整原文 +
///   `\n\n---\n\n# 译文\n\n`，译文按 chapter 分组（`##` 组标题，保持章节
///   首次出现序；chapter 为 None 归 `（无章节）`），组内按文档序以空行分段。
///   附录内译文一律纯文本段落（标题层级归附录自身的分组结构）。**表格单元
///   不进附录**（表格格译文无处安放——附录是段落流），正文表格原样渲染。
///   全文无命中译文时不追加空附录（输出即 [`to_markdown`]）。
///
/// 与 [`to_markdown`] 的渲染差异：双语遍历不做相邻列表合并（锚点对齐优先，
/// 列表项逐条独立）；List/Quote 的译文为纯文本，Markdown 渲染中作为前文
/// 续行/正文出现；Table 块按译后网格渲染（单元格锚点逐格查译文，无任何
/// 命中格时输出与 [`to_markdown`] 的表格渲染逐字节一致）。
///
/// `TranslationPair::source` 在此**忽略**（md 无重解析，锚点与 doc 同对象）：
/// 回写依据与输入 `doc` 是同一份块序，① 提取与 ④ 回写之间不存在文件变更
/// 边界，源校验无从谈起——二元组与三元组（含不一致源）形态行为一致。
pub fn to_bilingual_markdown_with(
    doc: &Document,
    pairs: &[TranslationPair],
    strategy: BiStrategy,
) -> String {
    // md 无重解析，锚点与 doc 同对象：忽略 source（二元组/三元组形态一致）
    let map: std::collections::HashMap<&str, &str> = pairs
        .iter()
        .map(|p| (p.id.as_str(), p.translation.as_str()))
        .collect();

    if strategy == BiStrategy::OriginalPlusAppendix {
        return original_plus_appendix(doc, &map);
    }

    let mut out: Vec<String> = Vec::new();
    for (p_idx, page) in doc.pages.iter().enumerate() {
        let page_name = page.name.clone().unwrap_or_else(|| p_idx.to_string());
        for (b_idx, b) in page.blocks.iter().enumerate() {
            // 表格块：按单元格锚点查译文，渲染译后网格（与提取侧展开口径
            // 同源——translation_cell_id 单点定义，两侧 id 不漂移）。无结构
            // 的 Table 块与 to_markdown 同口径渲染为空、跳过。
            if b.kind == BlockKind::Table {
                let Some(t) = b.table.as_ref() else {
                    continue;
                };
                let grid: Vec<Vec<String>> = t
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(r, row)| {
                        row.iter()
                            .enumerate()
                            .map(|(c, cell)| {
                                // 原格与 table_md 同口径（不 trim，只转义）：
                                // 无命中格的表格与 to_markdown 输出逐字节一致
                                let orig = escape_md_cell(cell);
                                match map
                                    .get(translation_cell_id(&page_name, b_idx, r, c).as_str())
                                {
                                    None => orig,
                                    Some(tr) => match strategy {
                                        BiStrategy::TranslationOnly => escape_md_cell(tr.trim()),
                                        BiStrategy::BilingualInline => {
                                            format!("{orig}<br>{}", escape_md_cell(tr.trim()))
                                        }
                                        BiStrategy::OriginalPlusAppendix => {
                                            unreachable!("已在分支前提前返回")
                                        }
                                    },
                                }
                            })
                            .collect()
                    })
                    .collect();
                let rendered = table_rows_md(&grid);
                if !rendered.is_empty() {
                    out.push(rendered);
                }
                continue;
            }
            let rendered = block_md(b);
            if rendered.is_empty() {
                continue;
            }
            let translation = if translation_candidate(b, DEFAULT_TRANSLATION_MIN_CHARS) {
                map.get(translation_id(&page_name, b_idx).as_str()).copied()
            } else {
                None
            };
            match translation {
                None => out.push(rendered),
                Some(t) => match strategy {
                    BiStrategy::BilingualInline => {
                        out.push(format!("{rendered}\n{}", translation_md(b, t)));
                    }
                    BiStrategy::TranslationOnly => out.push(translation_md(b, t)),
                    BiStrategy::OriginalPlusAppendix => unreachable!("已在分支前提前返回"),
                },
            }
        }
    }
    out.join("\n\n")
}

/// [`BiStrategy::OriginalPlusAppendix`] 的输出形态：完整原文 + 按章分组附录。
fn original_plus_appendix(doc: &Document, map: &std::collections::HashMap<&str, &str>) -> String {
    let body = to_markdown(doc);
    // (chapter, 该章译文们)：保持章节首次出现序（遍历即文档序）
    let mut groups: Vec<(Option<String>, Vec<String>)> = Vec::new();
    for (p_idx, page) in doc.pages.iter().enumerate() {
        let page_name = page.name.clone().unwrap_or_else(|| p_idx.to_string());
        // 章节追踪与提取侧同口径：每个 Heading 都更新（含被 min_chars 滤掉的
        // 短标题，其自身章节即自身文本）；跨页不追踪（随页重置）
        let mut chapter: Option<String> = None;
        for (b_idx, b) in page.blocks.iter().enumerate() {
            if b.kind == BlockKind::Heading {
                chapter = Some(b.content.clone());
            }
            // 表格单元格单元（kind = Table）不在 translation_candidate 白名单
            // 内，结构性地不进附录（附录是段落流，格译文无处安放；表格正文
            // 由 body = to_markdown 原样渲染）；running（跨页重复页眉/页脚类）
            // 同样不进——与 writeback::appendix::to_appendix_pages 的默认口径
            // 一致（页眉译 N 遍灌满附录正是 running 检测的痛点场景）
            if !translation_candidate(b, DEFAULT_TRANSLATION_MIN_CHARS) || block_running(b) {
                continue;
            }
            let t = match map.get(translation_id(&page_name, b_idx).as_str()).copied() {
                Some(t) => t,
                None => continue,
            };
            match groups
                .iter_mut()
                .find(|(c, _)| c.as_deref() == chapter.as_deref())
            {
                Some((_, texts)) => texts.push(t.trim().to_string()),
                None => groups.push((chapter.clone(), vec![t.trim().to_string()])),
            }
        }
    }
    if groups.is_empty() {
        return body; // 无命中译文：不追加空附录
    }
    let mut appendix: Vec<String> = vec!["---".into(), "# 译文".into()];
    for (chapter, texts) in groups {
        appendix.push(format!(
            "## {}\n\n{}",
            chapter.as_deref().unwrap_or("（无章节）"),
            texts.join("\n\n")
        ));
    }
    format!("{body}\n\n{}", appendix.join("\n\n"))
}


// ---------------------------------------------------------------------------
// RAG 分块输出（docparse-plan §13 M4）：语义边界优先的检索块
// ---------------------------------------------------------------------------

/// [`to_rag_chunks`] 的默认字符预算。
const DEFAULT_RAG_MAX_CHARS: usize = 1000;
/// chunk 内块文本的连接符（长度计入字符预算）。
const RAG_JOIN: &str = "\n\n";
/// [`RAG_JOIN`] 的字符数（`"\n\n"` 恰是 ASCII，字节数 == 字符数）。
const RAG_JOIN_LEN: usize = 2;

/// RAG 检索块：语义边界优先的文本切片（喂向量化/检索的工作单元）。
#[derive(Debug, Clone, PartialEq)]
pub struct RagChunk {
    /// 稳定锚点 `c{序}`（文档序，从 0 连续递增；块内容不变则重跑结果稳定）
    pub id: String,
    /// 起始块所在页（`Page.name`，无名为页序）。块可跨页续接，此字段记"块头"所在页。
    pub page: Option<String>,
    /// 最近上游 Heading 文本（同 TranslationUnit 口径取"最近一个 Heading"；
    /// 但 chunk 可跨页续接，故按文档序跨页追踪、不随页重置，见 [`to_rag_chunks_with`]）。
    pub chapter: Option<String>,
    /// 块文本：来源块 `Block.content` 原文按文档序以 `\n\n` 连接（不重渲染
    /// Markdown——需渲染态可按 `block_ids` 回查或走 [`to_markdown`]）。
    /// 与 `block_ids` 严格对应：text == 所指各块 content 的依次连接。
    pub text: String,
    /// 来源块锚点（`p{页}-b{块序}`，与 [`TranslationUnit::id`] 同口径）——
    /// 溯源与引用定位用（检索命中回写原文位置、未来双语对齐的基础）。
    pub block_ids: Vec<String>,
}

/// 累加进 chunk 的正文块（规则 ③）。Code/Table/Image 及 Chart/Note 一律不进
/// 检索流（规则 ⑤ 及其推广：结构性/附属内容对向量检索是噪音）。
fn is_rag_body(kind: BlockKind) -> bool {
    matches!(kind, BlockKind::Paragraph | BlockKind::Quote | BlockKind::List)
}

/// 按 `DEFAULT_RAG_MAX_CHARS`（1000 字符）把 Document 切成 RAG 检索块。
pub fn to_rag_chunks(doc: &Document) -> Vec<RagChunk> {
    to_rag_chunks_with(doc, DEFAULT_RAG_MAX_CHARS)
}

/// [`to_rag_chunks`] 带自定义字符预算。边界策略（语义边界优先）：
///
/// 1. **绝不跨 Heading**：章边界即块边界（正文绝不与下一章标题同块）；
/// 2. **Heading 总是开新块**（预算未满也切），且标题文本随块入 `text`——
///    检索块自包含（embedding 输入自带章节信号），`chapter` 另供过滤/元数据。
///    连续 Heading（如 H1 紧跟 H2）各自成块（H1 独占标题块），下游可按
///    `block_ids` 自行并块；
/// 3. **Paragraph/Quote/List 逐块累加**：加入后总字符（含连接符）超预算即
///    开新块——贪心装填，每块完整入块、绝不在块内截断；
/// 4. **单块自身超预算不硬切**：保语义完整，允许超长块独占一个 chunk
///    （是否二次切分留给下游按 embedding 模型上限决定）；
/// 5. **Code/Table/Image 不进 chunk**（Chart/Note 同理，见 `is_rag_body`）。
///
/// 与 [`to_translation_units`] 的两处口径差异（均为 chunk 语义所迫）：
/// - **页边界不是块边界**：物理分页无语义，正文跨页续接同一 chunk
///   （`page` 记起始页；跨页块靠 `block_ids` 里的页锚点精确定位）；
/// - **章节上下文跨页追踪**：`chapter` 取块起始处最近的上游 Heading
///   （预算切分产生的续块继承原章；TranslationUnit 因单元不跨页才按页重置）。
///
/// 极端预算（如 `max_chars = 0`）退化为逐块一 chunk；空文档或无正文块的
/// 文档返回空 Vec。
pub fn to_rag_chunks_with(doc: &Document, max_chars: usize) -> Vec<RagChunk> {
    /// 组装中的 chunk（封装口只开 new/push/would_overflow，预算口径不外泄）。
    struct Pending {
        page: Option<String>,
        chapter: Option<String>,
        texts: Vec<String>,
        ids: Vec<String>,
        chars: usize,
    }

    impl Pending {
        fn new(page: String, chapter: Option<String>, text: String, id: String) -> Self {
            Pending {
                chars: text.chars().count(),
                page: Some(page),
                chapter,
                texts: vec![text],
                ids: vec![id],
            }
        }

        fn push(&mut self, text: String, id: String) {
            self.chars += RAG_JOIN_LEN + text.chars().count();
            self.texts.push(text);
            self.ids.push(id);
        }

        fn would_overflow(&self, len: usize, max_chars: usize) -> bool {
            self.chars + RAG_JOIN_LEN + len > max_chars
        }
    }

    let mut chunks: Vec<RagChunk> = Vec::new();
    let mut pending: Option<Pending> = None;
    // 章节上下文：按文档序跨页追踪（见函数级注释）
    let mut chapter: Option<String> = None;

    let close = |pending: &mut Option<Pending>, out: &mut Vec<RagChunk>| {
        if let Some(p) = pending.take() {
            out.push(RagChunk {
                id: format!("c{}", out.len()),
                page: p.page,
                chapter: p.chapter,
                text: p.texts.join(RAG_JOIN),
                block_ids: p.ids,
            });
        }
    };

    for (p_idx, page) in doc.pages.iter().enumerate() {
        let page_name = page.name.clone().unwrap_or_else(|| p_idx.to_string());
        for (b_idx, b) in page.blocks.iter().enumerate() {
            if b.content.trim().is_empty() {
                continue; // 空内容块（含未 OCR 的 Image）无文本可切
            }
            let anchor = translation_id(&page_name, b_idx);
            if b.kind == BlockKind::Heading {
                // 规则 ①②：章边界即块边界，Heading 随文本开新块
                close(&mut pending, &mut chunks);
                chapter = Some(b.content.clone());
                pending = Some(Pending::new(
                    page_name.clone(),
                    chapter.clone(),
                    b.content.clone(),
                    anchor,
                ));
            } else if is_rag_body(b.kind) {
                let len = b.content.chars().count();
                // 规则 ③：累加超预算先封口再装；规则 ④：块本身永不截断
                if matches!(pending.as_ref(), Some(p) if p.would_overflow(len, max_chars)) {
                    close(&mut pending, &mut chunks);
                }
                match &mut pending {
                    Some(p) => p.push(b.content.clone(), anchor),
                    None => {
                        pending = Some(Pending::new(
                            page_name.clone(),
                            chapter.clone(),
                            b.content.clone(),
                            anchor,
                        ))
                    }
                }
            }
            // 其余 kind（Code/Table/Image/Chart/Note）：规则 ⑤，跳过
        }
    }
    close(&mut pending, &mut chunks);
    chunks
}

#[cfg(test)]
#[path = "emit_tests.rs"]
mod tests;
