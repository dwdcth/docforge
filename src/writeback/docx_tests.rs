use super::*;
use crate::writeback::open_zip;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;

use crate::emit::to_translation_units;
use crate::emit::TranslationPair;
use crate::model::BlockKind;
use crate::model::BlockKind::{Heading, Paragraph, Table};

/// heading + 两段（第二段仅 1 字符）+ 表格 + 尾段（含实体）。
const DOCUMENT_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>第一章 引言</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>这是第一段正文，用于测试。</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>乙</w:t></w:r></w:p>"#,
    r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>表头甲</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>表头乙</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    r#"<w:p><w:r><w:t>表格之后的段落，含 &amp; 符号。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 同 DOCUMENT_XML，但 body 以 sectPr 结尾（OriginalPlusAppendix 的插位考点）。
const SECTPR_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>第一章 引言</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>这是第一段正文，用于测试。</w:t></w:r></w:p>"#,
    r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>表头甲</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>表头乙</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>"#,
    r#"</w:body></w:document>"#
);

const STYLES_XML: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:styleId="Heading1"><w:name w:val="heading 1"/></w:style></w:styles>"#;

/// sdt（内容控件）fixture：表格 + sdt 内段落（sdt 位测试与枚举等价
/// 属性测试共用）。
const SDT_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>表甲</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    r#"<w:sdt><w:sdtPr/><w:sdtContent><w:p><w:r><w:t>控件里的段落。</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
    r#"</w:body></w:document>"#
);
const SPAN_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:tbl>"#,
    r#"<w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>跨列标题</w:t></w:r></w:p></w:tc></w:tr>"#,
    r#"<w:tr><w:tc><w:tcPr><w:gridSpan w:val="3"/></w:tcPr><w:p><w:r><w:t>甲</w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t>乙</w:t></w:r></w:p></w:tc></w:tr>"#,
    r#"<w:tr><w:tc><w:p><w:r><w:t>丙</w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t xml:space="preserve"> </w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t>丁</w:t></w:r></w:p></w:tc></w:tr>"#,
    r#"</w:tbl></w:body></w:document>"#
);

const NESTED_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:tbl><w:tr>"#,
    r#"<w:tc><w:p><w:r><w:t>外格</w:t></w:r></w:p>"#,
    r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>内甲</w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t>内乙</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    r#"<w:p><w:r><w:t>尾段</w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t>普通格</w:t></w:r></w:p></w:tc>"#,
    r#"</w:tr></w:tbl>"#,
    r#"</w:body></w:document>"#
);

const CELL_INLINE_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:tbl><w:tr>"#,
    r#"<w:tc><w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>甲段一</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>甲段二</w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t>乙</w:t></w:r></w:p></w:tc>"#,
    r#"</w:tr></w:tbl>"#,
    r#"</w:body></w:document>"#
);

/// 节尾段文档：唯一段落 pPr 内含 sectPr（该段是其节的最后一块）、body
/// 无裸节符（BilingualInline 译文段 pPr 剥离节符的考点）。
const SECTPR_PARA_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:pPr><w:r><w:t>节尾段落。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);


fn case_dir(case: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "docforge_writeback_docx_{}_{}",
        std::process::id(),
        case
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_docx(path: &Path, document_xml: &str) {
    let f = std::fs::File::create(path).unwrap();
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in [
        ("word/document.xml", document_xml),
        ("word/styles.xml", STYLES_XML),
        ("[Content_Types].xml", "<Types/>"),
    ] {
        zw.start_file(name, opts).unwrap();
        zw.write_all(body.as_bytes()).unwrap();
    }
    zw.finish().unwrap();
}

/// 与 writeback 同一套装配（= 提取侧 register_defaults 的行为）。
/// `parse` 是 ParseCapability trait 方法（解析主体在 parse_with_spans，
/// trait 实现委托丢弃 sidecar）——测试模块显式引入作用域。
fn parse_doc(path: &Path) -> crate::model::Document {
    use crate::plugin::ParseCapability as _;
    let raw = DocxRawBackend::default()
        .parse(path)
        .unwrap();
    OfficePlugin::default().assemble(&raw)
}

fn blocks(path: &Path) -> Vec<crate::model::Block> {
    parse_doc(path).pages[0].blocks.clone()
}

/// 回写消费的单元流 id（wave2 起全量：段落单元 + 表格格单元按文档序
/// 交错，与 XML 扫描的段落位 + 格位一一配对）。
fn unit_ids(path: &Path) -> Vec<String> {
    to_translation_units(&parse_doc(path))
        .into_iter()
        .map(|u| u.id)
        .collect()
}

fn write(
    in_path: &Path,
    out_path: &Path,
    tr: &[(&str, &str)],
    strategy: BiStrategy,
) -> WritebackReport {
    let pairs: Vec<TranslationPair> = tr
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()).into())
        .collect();
    writeback_docx(in_path, &pairs, strategy, out_path).unwrap()
}

fn entry_str(zip_path: &Path, name: &str) -> String {
    let mut z = open_zip(zip_path).unwrap();
    let mut s = String::new();
    z.by_name(name)
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}

/// 金测（核心验收）：BilingualInline 往返 —— 块序原/译交错、表格与
/// 1 字符短段不受扰、未匹配 id 忽略、译文转义往返、其余部件字节透传。
#[test]
fn roundtrip_bilingual_inline() {
    let dir = case_dir("inline");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, DOCUMENT_XML);
    write(
        &in_path,
        &out_path,
        &[
            ("p0-b0", "Chapter 1 Introduction"),
            ("p0-b1", "This is the first paragraph for testing."),
            ("p0-b4", "After the table & more."),
            ("p0-b99", "bogus"), // 未匹配 id：忽略
        ],
        BiStrategy::BilingualInline,
    );

    // 回写消费单元流全量：短段占 b2 不进翻译流（1 字符 < min_chars）；
    // 表格占 b3，格单元 p0-b3-r0c0/r0c1 在流中但未给译文 → 格原样
    assert_eq!(
        unit_ids(&in_path),
        ["p0-b0", "p0-b1", "p0-b3-r0c0", "p0-b3-r0c1", "p0-b4"]
    );

    let got = blocks(&out_path);
    let kinds: Vec<BlockKind> = got.iter().map(|b| b.kind).collect();
    assert_eq!(
        kinds,
        vec![
            Heading, Heading, // 原标题 + 译标题（复制 Heading1 pPr → 仍是标题）
            Paragraph, Paragraph, // 原段 + 译段
            Paragraph, // 1 字符短段：不占翻译位，原样、无译邻段
            Table,     // 表格不受扰
            Paragraph, Paragraph, // 尾段原 + 译
        ]
    );
    assert_eq!(got[0].content, "第一章 引言");
    assert_eq!(got[1].content, "Chapter 1 Introduction");
    assert_eq!(got[1].level, Some(1), "译段复制 pStyle Heading1");
    assert_eq!(got[2].content, "这是第一段正文，用于测试。");
    assert_eq!(got[3].content, "This is the first paragraph for testing.");
    assert_eq!(got[4].content, "乙");
    let table = got[5].table.as_ref().unwrap();
    assert_eq!(
        table.rows,
        vec![vec!["表头甲".to_string(), "表头乙".to_string()]]
    );
    assert_eq!(got[6].content, "表格之后的段落，含 & 符号。");
    assert_eq!(got[7].content, "After the table & more.", "译文 & 转义往返");

    // 其余部件字节透传 + 条目数不变
    let mut zin = open_zip(&in_path).unwrap();
    let mut zout = open_zip(&out_path).unwrap();
    assert_eq!(zout.len(), 3);
    let mut a = String::new();
    let mut b = String::new();
    zin.by_name("word/styles.xml").unwrap().read_to_string(&mut a).unwrap();
    zout.by_name("word/styles.xml").unwrap().read_to_string(&mut b).unwrap();
    assert_eq!(a, b);

    let _ = std::fs::remove_dir_all(&dir);
}

/// TranslationOnly：首 w:t 换译文，其余清空；未翻译段与表格原样；无插入。
#[test]
fn translation_only_replaces_text_keeps_rest() {
    let dir = case_dir("tonly");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, DOCUMENT_XML);
    write(
        &in_path,
        &out_path,
        &[("p0-b0", "Chapter 1"), ("p0-b4", "After the table.")],
        BiStrategy::TranslationOnly,
    );

    let got = blocks(&out_path);
    assert_eq!(got.len(), 5, "无插入：块数与原文一致");
    assert_eq!(got[0].kind, Heading);
    assert_eq!(got[0].content, "Chapter 1");
    assert_eq!(got[1].content, "这是第一段正文，用于测试。");
    assert_eq!(got[2].content, "乙");
    assert!(got[3].table.is_some());
    // 尾段文本被 &amp; 实体拆成多个 span：首 span 换译文、其余 span 清空
    assert_eq!(got[4].content, "After the table.");

    let _ = std::fs::remove_dir_all(&dir);
}

/// TranslationOnly 的 xml:space 口径（快路径形态变化）：段落位走快路径
/// （普通段落整段净荷替换）后，合成 `w:t` **恒带** preserve——旧形态：
/// 只有译文原文带边缘空白时才条件补标签（断言更新理由：快路径的干净
/// run 是合成件，防 Word 吞空格与合成段落同口径，不再依赖译文边缘空白
/// 判据）；格位仍走旧「首 `w:t` 原地替换」路径，条件补判据不变（译文
/// 带边缘空白才补）；写入文本均为配对期 trim 后的译文；重解析文本正确、
/// 块数与原文一致。
#[test]
fn translation_only_preserve_fast_path_always_fidelity_conditional() {
    let dir = case_dir("tonly-space");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, DOCUMENT_XML);
    write(
        &in_path,
        &out_path,
        &[
            ("p0-b0", "  Chapter 1  "),    // 段落位快路径：恒 preserve
            ("p0-b1", "Plain body"),       // 段落位快路径：恒 preserve（旧形态无）
            ("p0-b3-r0c0", " Cell Head "), // 格位保真路径：边缘空白 → 条件补
        ],
        BiStrategy::TranslationOnly,
    );

    let out_xml = entry_str(&out_path, "word/document.xml");
    // 段落位（快路径）：合成 w:t 恒带 preserve（写入文本 = trim 后译文）
    assert!(out_xml.contains(r#"<w:t xml:space="preserve">Chapter 1</w:t>"#));
    assert!(out_xml.contains(r#"<w:t xml:space="preserve">Plain body</w:t>"#));
    // 格位（旧口径不变）：译文带边缘空白 → 首 w:t 开始标签补 preserve
    assert!(out_xml.contains(r#"<w:t xml:space="preserve">Cell Head</w:t>"#));
    // 全文档 preserve 恰三处（旧形态 2：段落位条件补只对带边缘空白者；
    // 新形态 3：两个段落位快路径恒带 preserve + 格位条件补一处）
    assert_eq!(out_xml.matches("xml:space").count(), 3);

    // 重解析：写入文本正确（trim 后译文），块数与原文一致（无插入）
    let got = blocks(&out_path);
    assert_eq!(got.len(), 5);
    assert_eq!(got[0].content, "Chapter 1");
    assert_eq!(got[1].content, "Plain body");
    let table = got[3].table.as_ref().unwrap();
    assert_eq!(
        table.rows,
        vec![vec!["Cell Head".to_string(), "表头乙".to_string()]]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 全部 id 未匹配：输出与原文解析结果逐块一致（透传）。
#[test]
fn unmatched_ids_leave_document_untouched() {
    let dir = case_dir("unmatched");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, DOCUMENT_XML);
    write(&in_path, &out_path, &[("p0-b42", "nope")], BiStrategy::BilingualInline);
    assert_eq!(blocks(&out_path), blocks(&in_path));
    let _ = std::fs::remove_dir_all(&dir);
}

/// OriginalPlusAppendix：正文不动，body 尾 sectPr 之前追加「译文」标题 + 译文段。
#[test]
fn appendix_appends_before_trailing_sectpr() {
    let dir = case_dir("appendix");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, SECTPR_XML);
    write(
        &in_path,
        &out_path,
        &[
            ("p0-b0", "Chapter 1 Introduction"),
            ("p0-b1", "This is the first paragraph for testing."),
        ],
        BiStrategy::OriginalPlusAppendix,
    );

    let orig = blocks(&in_path);
    let got = blocks(&out_path);
    assert_eq!(got.len(), orig.len() + 3, "追加标题 1 + 译文段 2");
    assert_eq!(got[..orig.len()], orig[..], "正文逐块不动");
    assert_eq!(got[orig.len()].kind, Heading);
    assert_eq!(got[orig.len()].content, "译文");
    assert_eq!(got[orig.len() + 1].content, "Chapter 1 Introduction");
    assert_eq!(got[orig.len() + 2].content, "This is the first paragraph for testing.");

    // XML 层：sectPr 仍在 body 末尾，且位于全部译文段之后
    let out_xml = entry_str(&out_path, "word/document.xml");
    let sect = out_xml.rfind("<w:sectPr").unwrap();
    let last_tr = out_xml.rfind("This is the first paragraph for testing.").unwrap();
    assert!(last_tr < sect, "附录插在 sectPr 之前");
    assert!(out_xml[sect..].contains("</w:body>"), "sectPr 仍收尾");

    let _ = std::fs::remove_dir_all(&dir);
}

/// BilingualInline 的节符剥离（保真小项②）：原段是节尾段（pPr 内含
/// sectPr）时，追加的译文段复制 pPr 但**不含**节符——节符即换页边界，
/// 复制会让双语段之间多出一页空白（节交替金测否决过的同款缺陷，见模块
/// 头）。原段字节原样（节符保留在原段）、全文档 sectPr 恰一处、重解析
/// 正常。
#[test]
fn inline_append_strips_sectpr_from_copied_ppr() {
    let dir = case_dir("inline-sectpr");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, SECTPR_PARA_XML);
    assert_eq!(unit_ids(&in_path), ["p0-b0"]);

    write(
        &in_path,
        &out_path,
        &[("p0-b0", "Sect end para.")],
        BiStrategy::BilingualInline,
    );

    let out_xml = entry_str(&out_path, "word/document.xml");
    // 原段字节原样：节符保留在原段 pPr 内
    assert!(out_xml.contains(
        r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:pPr><w:r><w:t>节尾段落。</w:t></w:r></w:p>"#
    ));
    // 译文段：pPr 克隆但节符已剔除（剩空 pPr）
    assert!(out_xml.contains(
        r#"<w:p><w:pPr></w:pPr><w:r><w:t xml:space="preserve">Sect end para.</w:t></w:r></w:p>"#
    ));
    // 全文档 sectPr 恰一处（= 原段节符；译文段无拷贝）
    assert_eq!(out_xml.matches("<w:sectPr").count(), 1, "译文段不得复制节符");

    // 重解析：原段 + 译段，文本正确（节符段/空 pPr 段不产额外块）
    let got = blocks(&out_path);
    assert_eq!(
        got.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(),
        ["节尾段落。", "Sect end para."]
    );
    assert!(got.iter().all(|b| b.kind == Paragraph));

    let _ = std::fs::remove_dir_all(&dir);
}

/// sdt（内容控件）里的段落也是候选位；表格产格单元（未给译文 → 原样）。
#[test]
fn sdt_paragraphs_are_slots_and_tables_skipped() {
    let dir = case_dir("sdt");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, SDT_XML);

    // 表格产 Table 块并按格展开（b0 → 格单元 r0c0）；sdt 段落是 b1
    assert_eq!(unit_ids(&in_path), ["p0-b0-r0c0", "p0-b1"]);

    write(
        &in_path,
        &out_path,
        &[("p0-b1", "Slot inside content control.")],
        BiStrategy::BilingualInline,
    );
    let got = blocks(&out_path);
    assert_eq!(got.len(), 3);
    assert_eq!(got[0].kind, Table);
    assert_eq!(got[1].content, "控件里的段落。");
    assert_eq!(got[2].content, "Slot inside content control.");

    let _ = std::fs::remove_dir_all(&dir);
}

// -------------------------------------------------------------------------
// 表格单元格级替换（wave2）金测
// -------------------------------------------------------------------------

/// 两行表格 + 前后段落的文档：tblPr 边框 / tcPr 列宽属性字节用于断言
/// 表格结构原样。
const TABLE_DOC_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:t>表格前的段落。</w:t></w:r></w:p>"#,
    r#"<w:tbl><w:tblPr><w:tblBorders><w:top w:val="single"/></w:tblBorders></w:tblPr>"#,
    r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="4500" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>名称</w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t>数值</w:t></w:r></w:p></w:tc></w:tr>"#,
    r#"<w:tr><w:tc><w:p><w:r><w:t>电压</w:t></w:r></w:p></w:tc>"#,
    r#"<w:tc><w:p><w:r><w:t>220</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    r#"<w:p><w:r><w:t>表格后的段落。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 金测（表格核心验收）：TranslationOnly 单元格级替换往返 —— 单元流全量
/// 提取 → 逐 id 给译文 → 回写 → 重解析：格文本 == 译文、非表格段落同样
/// 换文、未命中的格原样、tblPr/tcPr 结构字节原样、styles.xml 透传。
#[test]
fn translation_only_replaces_table_cells() {
    let dir = case_dir("tbl_tonly");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, TABLE_DOC_XML);

    // 单元流全量：段落单元 + 格单元按文档序交错（格阈值恒 1，"220" 也是单元）
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        [
            "p0-b0",
            "p0-b1-r0c0",
            "p0-b1-r0c1",
            "p0-b1-r1c0",
            "p0-b1-r1c1",
            "p0-b2",
        ]
    );
    // 除 r1c1 外全部给译文（部分命中：未命中的格原样）
    let translated: Vec<TranslationPair> = units
        .iter()
        .filter(|u| u.id != "p0-b1-r1c1")
        .map(|u| (u.id.clone(), format!("[{}]", u.text)).into())
        .collect();
    writeback_docx(&in_path, &translated, BiStrategy::TranslationOnly, &out_path).unwrap();

    let got = blocks(&out_path);
    assert_eq!(got.len(), 3, "TranslationOnly 无插入：块数与原文一致");
    assert_eq!(got[0].content, "[表格前的段落。]");
    let table = got[1].table.as_ref().unwrap();
    assert_eq!(
        table.rows,
        vec![
            vec!["[名称]".to_string(), "[数值]".to_string()],
            vec!["[电压]".to_string(), "220".to_string()], // r1c1 未给译文：原样
        ]
    );
    assert_eq!(got[2].content, "[表格后的段落。]");

    // 表格结构（边框/列宽属性字节）原样 + 其余部件透传
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert!(out_xml.contains(r#"<w:tblBorders><w:top w:val="single"/></w:tblBorders>"#));
    assert!(out_xml.contains(r#"<w:tcW w:w="4500" w:type="dxa"/>"#));
    let mut zin = open_zip(&in_path).unwrap();
    let mut zout = open_zip(&out_path).unwrap();
    let mut a = String::new();
    let mut b = String::new();
    zin.by_name("word/styles.xml").unwrap().read_to_string(&mut a).unwrap();
    zout.by_name("word/styles.xml").unwrap().read_to_string(&mut b).unwrap();
    assert_eq!(a, b);

    let _ = std::fs::remove_dir_all(&dir);
}

/// gridSpan / 空格对齐：解析侧一格一列（列 = `w:tc` 文档序，无网格坐标
/// 换算），跨列格列 = 0、被跨的网格列在 XML 无 `w:tc` 无位不写；空格占
/// 列位但不发单元（其后格的列号跳位）。
#[test]
fn gridspan_and_empty_cells_align_by_document_order() {
    let dir = case_dir("tbl_span");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, SPAN_XML);

    // 格阈值恒 1：单字符格（甲/乙/丙/丁）都进流；空格占 r2 列 1 但不发
    // 单元 → 丁的列 = 2；跨列格只是 (r,0)（无 gridSpan 展开）
    assert_eq!(
        unit_ids(&in_path),
        [
            "p0-b0-r0c0",
            "p0-b0-r1c0",
            "p0-b0-r1c1",
            "p0-b0-r2c0",
            "p0-b0-r2c2",
        ]
    );

    let units = to_translation_units(&parse_doc(&in_path));
    let translated: Vec<TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("译·{}", u.text)).into())
        .collect();
    writeback_docx(&in_path, &translated, BiStrategy::TranslationOnly, &out_path).unwrap();

    let out_blocks = blocks(&out_path);
    let table = out_blocks[0].table.as_ref().unwrap();
    assert_eq!(
        table.rows,
        vec![
            vec!["译·跨列标题".to_string()],
            vec!["译·甲".to_string(), "译·乙".to_string()],
            vec!["译·丙".to_string(), String::new(), "译·丁".to_string()],
        ]
    );
    // gridSpan 属性字节原样（结构不受写入扰动）
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert!(out_xml.contains(r#"<w:gridSpan w:val="2"/>"#));
    assert!(out_xml.contains(r#"<w:gridSpan w:val="3"/>"#));

    let _ = std::fs::remove_dir_all(&dir);
}

/// v1 简化口径钉死：含嵌套表的格——格位照常占位（格文本 = 直接段 join
/// 嵌套表展平串，与解析侧逐字节同口径 → 文本守卫通过）、不写入（原样），
/// 其余格照常替换；单元流全程对齐。
#[test]
fn nested_table_cell_occupies_slot_but_stays_unwritten() {
    let dir = case_dir("tbl_nested");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, NESTED_XML);

    // 格文本 = 直接段（外格/尾段）join 嵌套表展平串（行内 `,`）——解析侧同口径
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units
            .iter()
            .map(|u| (u.id.as_str(), u.text.as_str()))
            .collect::<Vec<_>>(),
        [
            ("p0-b0-r0c0", "外格\n内甲,内乙\n尾段"),
            ("p0-b0-r0c1", "普通格"),
        ]
    );

    // 两个格位都在流上且文本守卫通过（格文本与单元文本同源 → 不因守卫
    // 漏配；配对是位置的，守卫只把关写不写）
    let translated: Vec<TranslationPair> = vec![
        ("p0-b0-r0c0".to_string(), "[外格]".to_string()).into(),
        ("p0-b0-r0c1".to_string(), "[普通格]".to_string()).into(),
    ];
    let (_raw, sidecar, xml) = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse_with_spans(&in_path)
        .unwrap();
    let slots = slots_from_sidecar(&units, &sidecar, &xml);
    let map = pair_map(&translated);
    let mut probe = WritebackReport::default();
    let matched = matched_translations(&slots, &units, &map, &mut probe);
    assert_eq!(
        matched.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        [0, 1],
        "两个格位都命中（信物寻址精确 + 文本同源）"
    );
    assert!(probe.skipped.is_empty(), "守卫通过：无跳过");

    // TranslationOnly：嵌套格不写（原样 → 记结构跳过），普通格替换
    let report =
        writeback_docx(&in_path, &translated, BiStrategy::TranslationOnly, &out_path).unwrap();
    assert_eq!(report.written, 1, "普通格写入");
    assert_eq!(
        report.skipped,
        [(
            "p0-b0-r0c0".to_string(),
            "结构限制（嵌套表格）".to_string()
        )]
    );
    let out_blocks = blocks(&out_path);
    let table = out_blocks[0].table.as_ref().unwrap();
    assert_eq!(
        table.rows,
        vec![vec![
            "外格\n内甲,内乙\n尾段".to_string(),
            "[普通格]".to_string(),
        ]]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// BilingualInline：格内最后一段之后追加译段（复制格内首段 pPr，独成
/// `w:p` 而非 `w:br` 软换行；译段 run 带固定 9pt 小字号 rPr）；多段落格
/// 重解析 = 原文 join 译文（提取侧格内多段落 join 同口径）。
#[test]
fn bilingual_inline_appends_translation_paragraph_in_cell() {
    let dir = case_dir("tbl_inline");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, CELL_INLINE_XML);

    // 格文本 = 格内多段落 join（提取侧同口径）
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units
            .iter()
            .map(|u| (u.id.as_str(), u.text.as_str()))
            .collect::<Vec<_>>(),
        [("p0-b0-r0c0", "甲段一\n甲段二"), ("p0-b0-r0c1", "乙")]
    );

    let translated: Vec<TranslationPair> = vec![
        ("p0-b0-r0c0".to_string(), "Cell translation".to_string()).into(),
        ("p0-b0-r0c1".to_string(), "Beta".to_string()).into(),
    ];
    writeback_docx(&in_path, &translated, BiStrategy::BilingualInline, &out_path).unwrap();

    let out_blocks = blocks(&out_path);
    let table = out_blocks[0].table.as_ref().unwrap();
    assert_eq!(
        table.rows,
        vec![vec![
            "甲段一\n甲段二\nCell translation".to_string(),
            "乙\nBeta".to_string(),
        ]]
    );
    // 追加段复制格内首段的 pPr（Heading2），独成 w:p；译段 run 带 9pt
    // 小字号（sz/szCs = 18 半点，全新最小 rPr 不复制原 run rPr）
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert!(out_xml.contains(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:rPr><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr><w:t xml:space="preserve">Cell translation</w:t></w:r></w:p>"#
    ));
    // 无 pPr 的格（乙）：译段同样带小字号 rPr（rPr 居 w:r 首位）
    assert!(out_xml.contains(
        r#"<w:p><w:r><w:rPr><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr><w:t xml:space="preserve">Beta</w:t></w:r></w:p>"#
    ));
    // 译文 run 全部带 sz/szCs（每个 sz 都配对 szCs，值恒 18 半点 = 9pt）
    assert_eq!(out_xml.matches(r#"<w:sz w:val="18"/>"#).count(), 2);
    assert_eq!(out_xml.matches(r#"<w:szCs w:val="18"/>"#).count(), 2);
    // 原段 run 无 rPr（小字号只落在追加的译段上；甲段二无 pPr，字节原样）
    assert!(out_xml.contains("<w:p><w:r><w:t>甲段二</w:t></w:r></w:p>"));
    assert_eq!(
        out_xml.matches("<w:p>").count(),
        5,
        "格1 两原段 + 译段、格2 原段 + 译段"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// OriginalPlusAppendix：表格不进附录（格位照常配对消费，条目被过滤），
/// 正文格文本原样；附录只收段落译文。
#[test]
fn appendix_excludes_table_cells_table_kept_intact() {
    let dir = case_dir("tbl_appendix");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, TABLE_DOC_XML);

    // 全部单元（含格）都给译文：附录仍只收段落
    let units = to_translation_units(&parse_doc(&in_path));
    let translated: Vec<TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("[{}]", u.text)).into())
        .collect();
    let report =
        writeback_docx(&in_path, &translated, BiStrategy::OriginalPlusAppendix, &out_path)
            .unwrap();
    // 报告：written 只计附录写入的段落译文；格译文按设计不进附录 → 记跳过
    assert_eq!(report.written, 2, "附录只写两个段落译文");
    assert_eq!(report.skipped.len(), 4, "四个格译文记结构跳过");
    assert!(report
        .skipped
        .iter()
        .all(|(id, r)| id.starts_with("p0-b1-r") && r == "结构限制（附录不含表格）"));

    let orig = blocks(&in_path);
    let got = blocks(&out_path);
    assert_eq!(
        got.len(),
        orig.len() + 3,
        "追加标题 1 + 段落译文 2（格单元不进附录）"
    );
    assert_eq!(got[..orig.len()], orig[..], "正文逐块不动（表格格文本原样）");
    let appendix: Vec<&str> = got[orig.len() + 1..]
        .iter()
        .map(|b| b.content.as_str())
        .collect();
    assert_eq!(appendix, ["[表格前的段落。]", "[表格后的段落。]"]);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 文本守卫（格位同款）：位文本 ≠ 单元文本 → 不写（宁漏勿错）；
/// 位置配对是权威，文本守卫只把关写不写。
#[test]
fn cell_text_guard_skips_mismatched_slot() {
    let unit = |id: &str, text: &str, kind: BlockKind| crate::emit::TranslationUnit {
        id: id.to_string(),
        page: Some("0".to_string()),
        kind,
        text: text.to_string(),
        source: crate::model::BlockSource::Native,
        confidence: None,
        lang: None,
        chapter: None,
        header: false,
        running: false,
        source_token: None,
    };
    let pairs: Vec<TranslationPair> = [
        ("p0-b0-r0c0".to_string(), "格译文".to_string()),
        ("p0-b1".to_string(), "段译文".to_string()),
    ]
    .iter()
    .map(|(a, b)| (a.clone(), b.clone()).into())
    .collect();
    let map = pair_map(&pairs);

    // 格文本 / 段落文本都与对应单元不一致 → 全部不命中
    let slots = [
        Slot::Cell(CellSlot {
            text: "格文本",
            paras: Vec::new(),
            has_nested_table: false,
        }),
        Slot::Para(ParaSlot {
            end: 0,
            text: "段落文本",
            ppr: None,
            text_spans: &[],
            wt_spans: &[],
            dominant_rpr: None,
            has_non_text_inline: false,
            inner_content: (0, 0),
        }),
    ];
    let units = vec![
        unit("p0-b0-r0c0", "单元文本甲", Table),
        unit("p0-b1", "单元文本乙", Paragraph),
    ];
    let mut report = WritebackReport::default();
    assert!(
        matched_translations(&slots, &units, &map, &mut report).is_empty(),
        "文本不一致的位不写"
    );
    // 守卫失败补记因（只收有译文者：两个 id 都有译文 → 都记）
    assert_eq!(
        report.skipped,
        [
            ("p0-b0-r0c0".to_string(), "文本守卫不一致".to_string()),
            ("p0-b1".to_string(), "文本守卫不一致".to_string()),
        ]
    );

    // 反例：文本一致时照常命中（守卫只把关写不写，不破坏流配对）
    let ok_units = vec![
        unit("p0-b0-r0c0", "格文本", Table),
        unit("p0-b1", "段落文本", Paragraph),
    ];
    let mut report = WritebackReport::default();
    assert_eq!(
        matched_translations(&slots, &ok_units, &map, &mut report),
        vec![(0, "格译文"), (1, "段译文")]
    );
    assert!(
        report.skipped.is_empty(),
        "守卫通过：无跳过（written 由写入方累计，配对函数不计）"
    );
}

// -------------------------------------------------------------------------
// 节交替回写（writeback_docx_alternating）
// -------------------------------------------------------------------------

/// 两节文档：节1 横向（landscape，pPr 内 sectPr 的段落收节）、节2 纵向
/// （body 裸 sectPr 收尾）。
const MULTI_SECTION_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:t>第一节第一段。</w:t></w:r></w:p>"#,
    r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:pPr><w:r><w:t>第一节节尾段。</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>第二节首段。</w:t></w:r></w:p>"#,
    r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>"#,
    r#"</w:body></w:document>"#
);

/// 单节无节符无分页的退化文档（原文整体 + 分页 + 译文整体）。
const PLAIN_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:t>甲段正文。</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>乙段正文。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 单节多分页符文档：第二段以 `<w:br w:type="page"/>` 开启新页（整段归
/// 入新段的粗粒度近似考点）。
const PAGE_BREAK_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:t>甲页正文。</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:br w:type="page"/></w:r><w:r><w:t>乙页首段。</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>乙页次段。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 分节 + 表格文档：表格在节1 内（格单元译文进译文段的考点）。
const TABLE_SECTION_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:t>表格前的段落。</w:t></w:r></w:p>"#,
    r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>名称</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>数值</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:pPr><w:r><w:t>第一节节尾。</w:t></w:r></w:p>"#,
    r#"<w:p><w:r><w:t>第二节独段。</w:t></w:r></w:p>"#,
    r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>"#,
    r#"</w:body></w:document>"#
);

/// alternating 便捷入口（与 write 同款）。
fn alternating_write(in_path: &Path, out_path: &Path, tr: &[(&str, &str)]) -> WritebackReport {
    let pairs: Vec<TranslationPair> = tr
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()).into())
        .collect();
    writeback_docx_alternating(in_path, &pairs, out_path).unwrap()
}

/// 金测（核心验收）：节序 = 原1/译1/原2/译2、译文段 = 该段 TranslationOnly
/// 结果、原文段字节与输入一致、重解析（docforge parse = 重开 zip 解析）
/// 合法且文本正确；裸 sectPr 仍居末。
#[test]
fn alternating_sections_roundtrip() {
    let dir = case_dir("alt-sections");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, MULTI_SECTION_XML);

    // 与 writeback_docx 同一单元流（无新锚点体系）
    assert_eq!(unit_ids(&in_path), ["p0-b0", "p0-b1", "p0-b2"]);

    alternating_write(
        &in_path,
        &out_path,
        &[
            ("p0-b0", "Section 1 para one."),
            ("p0-b1", "Section 1 last para."),
            ("p0-b2", "Section 2 first para."),
        ],
    );

    // 重解析：原/译按节交替（整段原文在前、整段译文在后；节符段、译
    // 文拷贝节符段、分页段都是空段不产块——解析侧 trim 非空才发块）
    let got = blocks(&out_path);
    assert_eq!(
        got.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(),
        [
            "第一节第一段。",
            "第一节节尾段。",
            "Section 1 para one.",
            "Section 1 last para.",
            "第二节首段。",
            "Section 2 first para.",
        ]
    );
    assert!(got.iter().all(|b| b.kind == Paragraph));

    // 原文段字节与输入一致（只插入，不修改既有内容）
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert!(out_xml.contains(
        r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:pPr><w:r><w:t>第一节节尾段。</w:t></w:r></w:p>"#
    ));
    assert!(out_xml.contains("<w:p><w:r><w:t>第二节首段。</w:t></w:r></w:p>"));

    // 结构不变量：landscape 节符 = 原 + 译文拷贝各一；尾节译文前的分页
    // 载体段仅一处；裸 sectPr 仍在 body 末尾且位于译文之后
    const LANDSCAPE: &str =
        r#"<w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr>"#;
    assert_eq!(out_xml.matches(LANDSCAPE).count(), 2);
    assert_eq!(out_xml.matches(PAGE_BREAK_P).count(), 1);
    let pbr = out_xml.find(PAGE_BREAK_P).unwrap();
    let p2 = out_xml.find("第二节首段。").unwrap();
    assert!(pbr > p2, "分页段在第二节原文之后");
    let sect = out_xml.rfind("<w:sectPr").unwrap();
    let tr2 = out_xml.rfind("Section 2 first para.").unwrap();
    assert!(tr2 < sect, "尾节译文插在裸 sectPr 之前");
    assert!(out_xml[sect..].contains("</w:body>"), "裸 sectPr 仍收尾");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 节保真：横向节的译文段 sectPr 与原节逐字节相同（译文段为字节拷贝
/// 自带节符、不追加载体段——设计取舍见模块头）；重开解析合法。
#[test]
fn alternating_translated_section_keeps_landscape_sectpr() {
    let dir = case_dir("alt-landscape");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, MULTI_SECTION_XML);
    // 只喂节1：节2 无命中不插译文段
    alternating_write(&in_path, &out_path, &[("p0-b0", "S1 P1."), ("p0-b1", "S1 P2.")]);

    let out_xml = entry_str(&out_path, "word/document.xml");
    // 译文段内的拷贝节符与原节符逐字节一致（同为横向：原 + 拷贝各一）
    const LANDSCAPE: &str =
        r#"<w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr>"#;
    assert_eq!(out_xml.matches(LANDSCAPE).count(), 2);
    // 译文节尾段 = 原段字节拷贝净荷替换（节符拷贝随 pPr 原字节保留而来；
    // 断言更新：旧形态首 w:t 原地换文无 preserve，新形态快路径合成 w:t
    // 恒带 preserve，pPr 含节符字节原样）
    assert!(out_xml.contains(
        r#"<w:p><w:pPr><w:sectPr><w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/></w:sectPr></w:pPr><w:r><w:t xml:space="preserve">S1 P2.</w:t></w:r></w:p>"#
    ));
    // 无命中段不插：第二节译文不存在、无分页载体段
    assert!(!out_xml.contains("Section 2"));
    assert_eq!(out_xml.matches(PAGE_BREAK_P).count(), 0);
    // 重开解析合法：原 3 块 + 节1 译文 2 块（整段原文在前、整段译文在后）
    let got = blocks(&out_path);
    assert_eq!(
        got.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(),
        ["第一节第一段。", "第一节节尾段。", "S1 P1.", "S1 P2.", "第二节首段。"]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 单节退化：无 sectPr 无分页 → 原文整体 + 独立分页段 + 译文整体。
#[test]
fn alternating_single_segment_degenerate() {
    let dir = case_dir("alt-degenerate");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, PLAIN_XML);
    alternating_write(
        &in_path,
        &out_path,
        &[("p0-b0", "Alpha body."), ("p0-b1", "Beta body.")],
    );

    let out_xml = entry_str(&out_path, "word/document.xml");
    // 插入结构：原文整体 + 分页段（恰一处，夹在原文与译文之间）+ 译文整体
    assert_eq!(out_xml.matches(PAGE_BREAK_P).count(), 1);
    // 原文段字节原样（alternating 只插入不修改）；断言更新：译文拷贝里
    // 的 Alpha 段走快路径 → 合成 w:t 恒带 preserve（旧形态原地换文无
    // preserve）；乙段原文未译字节原样
    assert!(out_xml.contains(&format!(
        "<w:p><w:r><w:t>乙段正文。</w:t></w:r></w:p>{PAGE_BREAK_P}\
         <w:p><w:r><w:t xml:space=\"preserve\">Alpha body.</w:t></w:r></w:p>"
    )));
    // 重解析：原 2 块 + 译 2 块
    let got = blocks(&out_path);
    assert_eq!(
        got.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(),
        ["甲段正文。", "乙段正文。", "Alpha body.", "Beta body."]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 分页符细分：单节多分页符 → 按分页符切段交替；以分页段落开启的段，
/// 译文段拷贝自带段首分页、不重复插分页段（否则译文段首双重分页留白页）。
#[test]
fn alternating_splits_by_page_breaks() {
    let dir = case_dir("alt-pagebreak");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, PAGE_BREAK_XML);
    // 单元流同 writeback_docx（分页 br 是文本占位 \n，不产生额外块）
    assert_eq!(unit_ids(&in_path), ["p0-b0", "p0-b1", "p0-b2"]);

    alternating_write(
        &in_path,
        &out_path,
        &[
            ("p0-b0", "Alpha page."),
            ("p0-b1", "Beta first."),
            ("p0-b2", "Beta second."),
        ],
    );

    // 重解析：甲页原/译 + 乙页原（两段）/译（两段）
    let got = blocks(&out_path);
    assert_eq!(
        got.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(),
        [
            "甲页正文。",
            "Alpha page.",
            "乙页首段。",
            "乙页次段。",
            "Beta first.",
            "Beta second.",
        ]
    );

    // 结构：甲页段（段首无分页）译文前插分页载体段恰一处；乙页段译文
    // 自带拷贝的段首分页。br 计 3 = 分页载体段 1 + 原乙页段 1 + 译文乙
    // 页首段 1
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert_eq!(out_xml.matches(PAGE_BREAK_P).count(), 1);
    assert_eq!(out_xml.matches(r#"<w:br w:type="page"/>"#).count(), 3);
    // 译文乙页首段 = 原段字节拷贝换文本（段首分页随拷贝而来）。该段含
    // 分页 br → has_non_text_inline → 走保真路径：分页载体字节原样、
    // 首 w:t 原地换文无 preserve——快路径整段替换会删掉分页 br、破节交
    // 替分页语义，这正是分页 br 列入内联物件判据的考点
    assert!(out_xml.contains(
        r#"<w:p><w:r><w:br w:type="page"/></w:r><w:r><w:t>Beta first.</w:t></w:r></w:p>"#
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

/// 部分命中：无命中段不插译文段（避免原样页翻两遍）；全书无命中 →
/// 原包透传（document.xml 也不动）。
#[test]
fn alternating_partial_hit_and_no_hit_passthrough() {
    let dir = case_dir("alt-partial");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, MULTI_SECTION_XML);

    // 只喂节1 首段：节2 无命中 → 不插译文段、无分页载体段
    alternating_write(&in_path, &out_path, &[("p0-b0", "S1 P1.")]);
    let got = blocks(&out_path);
    assert_eq!(
        got.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(),
        [
            "第一节第一段。",
            "第一节节尾段。", // 节1 整段原文在前
            "S1 P1.",
            "第一节节尾段。", // 节1 译文段内的未命中原样拷贝（译文段是完整正文拷贝）
            "第二节首段。",
        ]
    );
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert!(!out_xml.contains("Section 2"), "无命中段不插译文");
    assert_eq!(out_xml.matches(PAGE_BREAK_P).count(), 0, "尾节无命中：无分页段");

    // 全书无命中：输出 = 原包透传
    let out2 = dir.join("empty.docx");
    alternating_write(&in_path, &out2, &[]);
    assert_eq!(blocks(&out2), blocks(&in_path));
    assert_eq!(
        entry_str(&in_path, "word/document.xml"),
        entry_str(&out2, "word/document.xml"),
        "无命中连 document.xml 都不动"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 含表格段：格单元译文进译文段（既有编辑流按字节区间归属段、平移套
/// 用，表格格位口径不变），原文段内的表格原样。
#[test]
fn alternating_table_cell_edits_flow_into_translated_segment() {
    let dir = case_dir("alt-table");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, TABLE_SECTION_XML);

    // 同一单元流：段落 + 格位交错（无新锚点）
    assert_eq!(
        unit_ids(&in_path),
        ["p0-b0", "p0-b1-r0c0", "p0-b1-r0c1", "p0-b2", "p0-b3"]
    );

    alternating_write(
        &in_path,
        &out_path,
        &[
            ("p0-b0", "Before the table."),
            ("p0-b1-r0c0", "Name"),
            ("p0-b1-r0c1", "Value"),
            ("p0-b2", "Section 1 end."),
            // p0-b3 不喂：第二节无命中不插
        ],
    );

    // 重解析：原段（段+表+节尾）→ 译文段（段+表+节尾，格与段落全部
    // 译文）→ 第二节原段（无命中）
    let got = blocks(&out_path);
    assert_eq!(got.len(), 7);
    assert_eq!(got[0].content, "表格前的段落。");
    let orig_tbl = got[1].table.as_ref().unwrap();
    assert_eq!(
        orig_tbl.rows,
        vec![vec!["名称".to_string(), "数值".to_string()]]
    );
    assert_eq!(got[2].content, "第一节节尾。");
    assert_eq!(got[3].content, "Before the table.");
    let tr_tbl = got[4].table.as_ref().unwrap();
    assert_eq!(
        tr_tbl.rows,
        vec![vec!["Name".to_string(), "Value".to_string()]]
    );
    assert_eq!(got[5].content, "Section 1 end.");
    assert_eq!(got[6].content, "第二节独段。");

    // 结构不变量：表格两份（原 + 译文拷贝）；节符三份（节1 原 + 译文拷
    // 贝 + 裸 sectPr）；尾节无命中 → 无分页载体段
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert_eq!(out_xml.matches("<w:tbl>").count(), 2);
    assert_eq!(out_xml.matches("<w:sectPr>").count(), 3);
    assert_eq!(out_xml.matches(PAGE_BREAK_P).count(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

// -------------------------------------------------------------------------
// 译文对（TranslationPair）源校验 + 报告
// -------------------------------------------------------------------------

/// 源校验一致路径：携带①侧源文本（= to_translation_units 文本）的译文
/// 对，输出与不带源（迁移前 `(id, 译文)` 形态）逐字节等价；written 计数
/// 齐全（含格）。
#[test]
fn source_validated_pairs_produce_identical_output() {
    let dir = case_dir("src-ok");
    let in_path = dir.join("in.docx");
    let a = dir.join("a.docx");
    let b = dir.join("b.docx");
    build_docx(&in_path, DOCUMENT_XML);
    let units = to_translation_units(&parse_doc(&in_path));

    // 不带源：`(id, 译文)` 二元组 From（= 迁移前形态）
    let plain: Vec<TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("译·{}", u.text)).into())
        .collect();
    let rep_plain = writeback_docx(&in_path, &plain, BiStrategy::TranslationOnly, &a).unwrap();

    // 带一致源文本：`(id, 源, 译文)` 三元组 From
    let checked: Vec<TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), u.text.clone(), format!("译·{}", u.text)).into())
        .collect();
    let rep_checked =
        writeback_docx(&in_path, &checked, BiStrategy::TranslationOnly, &b).unwrap();

    // 逐字节等价：document.xml（其余部件本就透传）
    assert_eq!(
        entry_str(&a, "word/document.xml"),
        entry_str(&b, "word/document.xml"),
        "源一致 ⇒ 与无源形态输出逐字节一致"
    );
    assert_eq!(rep_checked.written, units.len(), "全部单元写入（含格）");
    assert!(rep_checked.skipped.is_empty(), "一致源不产生跳过");
    assert_eq!(rep_plain.written, rep_checked.written);
    assert_eq!(rep_plain.skipped, rep_checked.skipped);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 源校验失败路径：①源文本 ≠ ④文本 → 该单元跳过（报告记 id 与原因）、
/// 该处原文保留；段落与表格格各一例；一致单元照常写入（部分命中计数）。
#[test]
fn source_mismatch_skips_unit_keeps_original() {
    let dir = case_dir("src-bad");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, DOCUMENT_XML);
    let units = to_translation_units(&parse_doc(&in_path));

    // p0-b1（段落）与 p0-b3-r0c0（表格格）的①源文本被篡改；其余一致
    let bad = ["p0-b1", "p0-b3-r0c0"];
    let pairs: Vec<TranslationPair> = units
        .iter()
        .map(|u| {
            let src = if bad.contains(&u.id.as_str()) {
                format!("（提取后文件已变更）{}", u.text)
            } else {
                u.text.clone()
            };
            (u.id.clone(), src, format!("译·{}", u.text)).into()
        })
        .collect();
    let report =
        writeback_docx(&in_path, &pairs, BiStrategy::BilingualInline, &out_path).unwrap();

    assert_eq!(report.written, 3, "一致的 3 个单元写入（段 + 格 + 段）");
    assert_eq!(
        report.skipped,
        [
            (
                "p0-b1".to_string(),
                "源文本不一致（提取后文件已变更）".to_string()
            ),
            (
                "p0-b3-r0c0".to_string(),
                "源文本不一致（提取后文件已变更）".to_string()
            ),
        ],
        "跳过按文档序记 id 与原因"
    );

    // 跳过单元该处原文：段落无译邻段、格文本原样
    let got = blocks(&out_path);
    assert!(
        !got.iter().any(|b| b.content.contains("译·这是第一段")),
        "源不一致段落不写：{:?}",
        got.iter().map(|b| b.content.as_str()).collect::<Vec<_>>()
    );
    let table = got.iter().find(|b| b.table.is_some()).unwrap();
    assert_eq!(
        table.table.as_ref().unwrap().rows[0][0],
        "表头甲",
        "源不一致格原样"
    );
    // 一致单元照常写入：段落独立成块；表格格（Inline = 格内追加 w:p）
    // 重解析后格文本 = 原文 join 译文（格内段落拼接），落在 Table.rows
    assert!(got.iter().any(|b| b.content == "译·第一章 引言"));
    assert!(
        table
            .table
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .any(|r| r.iter().any(|c| c.contains("译·表头乙"))),
        "一致格写入（格文本 join 形态）"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 报告计数（部分命中 + 混合跳过原因）：源校验跳过与结构跳过（嵌套
/// 表格格）同场；written 只计实际写入；alternating 同口径透传并累计。
#[test]
fn report_counts_partial_hits_and_mixed_skips() {
    let dir = case_dir("report-mix");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, NESTED_XML);
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(units.len(), 2, "嵌套格 + 普通格");

    // 嵌套格源一致但结构不写；普通格源不一致
    let pairs: Vec<TranslationPair> = vec![
        (
            "p0-b0-r0c0".to_string(),
            "外格\n内甲,内乙\n尾段".to_string(),
            "[外格]".to_string(),
        )
            .into(),
        (
            "p0-b0-r0c1".to_string(),
            "（已变更）普通格".to_string(),
            "[普通格]".to_string(),
        )
            .into(),
    ];
    let report =
        writeback_docx(&in_path, &pairs, BiStrategy::TranslationOnly, &out_path).unwrap();

    assert_eq!(report.written, 0, "全部未写入");
    assert_eq!(
        report.skipped,
        [
            (
                "p0-b0-r0c1".to_string(),
                "源文本不一致（提取后文件已变更）".to_string()
            ),
            ("p0-b0-r0c0".to_string(), "结构限制（嵌套表格）".to_string()),
        ],
        "混合跳过原因（配对期源校验在前、写入期结构跳过在后）"
    );
    // 全跳过 → 无编辑 → 输出原样
    assert_eq!(blocks(&out_path), blocks(&in_path));

    // alternating 同口径：全跳过 → 无命中 → 原包透传，报告照常累计
    let alt = dir.join("alt.docx");
    let rep_alt = writeback_docx_alternating(&in_path, &pairs, &alt).unwrap();
    assert_eq!(rep_alt.written, 0);
    assert_eq!(rep_alt.skipped, report.skipped);
    assert_eq!(
        entry_str(&alt, "word/document.xml"),
        entry_str(&in_path, "word/document.xml"),
        "无命中连 document.xml 都不动"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// strip_sectpr 形态覆盖（保真小项②的纯函数面）：闭区间 / 自闭合 /
/// 带属性自闭合 / 前后内容保留 / 无节符字节原样 / 病态（无配对闭标签）
/// 保守保留。
#[test]
fn strip_sectpr_covers_all_forms() {
    assert_eq!(
        strip_sectpr(r#"<w:pPr><w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:pPr>"#),
        "<w:pPr></w:pPr>"
    );
    // 自闭合与带属性自闭合（防御分支；常见形态是闭区间）
    assert_eq!(strip_sectpr("<w:pPr><w:sectPr/></w:pPr>"), "<w:pPr></w:pPr>");
    assert_eq!(
        strip_sectpr(r#"<w:pPr><w:sectPr w:rsidR="00A1B2C3"/></w:pPr>"#),
        "<w:pPr></w:pPr>"
    );
    // 节符前后的 pPr 子元素逐字节保留
    assert_eq!(
        strip_sectpr(
            r#"<w:pPr><w:pStyle w:val="H1"/><w:sectPr><w:pgSz/></w:sectPr><w:spacing/></w:pPr>"#
        ),
        r#"<w:pPr><w:pStyle w:val="H1"/><w:spacing/></w:pPr>"#
    );
    // 无节符 / 空串：字节原样
    assert_eq!(
        strip_sectpr(r#"<w:pPr><w:pStyle w:val="H1"/></w:pPr>"#),
        r#"<w:pPr><w:pStyle w:val="H1"/></w:pPr>"#
    );
    assert_eq!(strip_sectpr(""), "");
    // 病态（unreachable：pPr 片段来自全文 quick-xml 解析成功之后）：保守保留原字节
    assert_eq!(
        strip_sectpr("<w:pPr><w:sectPr></w:pPr>"),
        "<w:pPr><w:sectPr></w:pPr>"
    );
}

/// preserve_space_tag_edit 判据与区间（保真小项①的纯函数面）：原文边缘
/// 空白 × 标签无属性 → 改写编辑（区间 = 开始标签，止于文本起点）；无边
/// 缘空白 / 标签已带属性（任意形态）/ 错锚（span 前最近 `<` 非 t 元素）
/// → None。
#[test]
fn preserve_space_tag_edit_gate_and_interval() {
    let xml = r#"<w:p><w:r><w:t>甲</w:t><w:t xml:space="preserve"> 乙 </w:t></w:r></w:p>"#;
    // 首个 w:t：文本起点 = `<w:t>` 之后；带边缘空白 → 补属性，
    // 编辑区间恰为开始标签 `[<, 文本起点)`
    let first_t = xml.find(">甲").unwrap() + 1;
    let (s, e, tag) = preserve_space_tag_edit(xml, first_t, " EN ").unwrap();
    assert_eq!(&xml[s..e], "<w:t>");
    assert_eq!(tag, "<w:t xml:space=\"preserve\">");
    assert_eq!(e, first_t, "标签编辑止于文本起点：与文本替换编辑区间相接不重叠");
    // 无边缘空白 → None（最小侵入）
    assert!(preserve_space_tag_edit(xml, first_t, "EN").is_none());
    // 标签已带 xml:space（第二个 w:t，任意形态子串命中）→ None
    let second_t = xml.find("> 乙 ").unwrap() + 1;
    assert!(preserve_space_tag_edit(xml, second_t, " EN ").is_none());
    // 错锚防御：span 左界之前最近 `<` 是 `<w:r>`（非 t 元素）→ None
    let run_end = xml.find("<w:r>").unwrap() + "<w:r>".len();
    assert!(preserve_space_tag_edit(xml, run_end, " EN ").is_none());
}

/// 枚举等价（发号↔单元流漂移报警器，影子割接后永久保留）：对全部 docx
/// fixture 断言「按单元信物从旁路槽位表解析出的位文本序列 ==
/// to_translation_units 文本序列」。位与单元同源后此不变量应结构成立——
/// 信物漏发/错位/格拆分漂移会在这里响亮失败（落空位文本为空 ≠ 单元文本），
/// 而不是在回写时静默守卫跳过。另验 `docx_body_close` 轻量定位与旧扫描
/// 器 body_close 同口径（`</w:body>` 起始偏移）。
#[test]
fn sidecar_slot_texts_enumerate_same_as_translation_units() {
    let fixtures: Vec<(&str, &str)> = vec![
        ("basic", DOCUMENT_XML),
        ("sectpr", SECTPR_XML),
        ("table", TABLE_DOC_XML),
        ("gridspan", SPAN_XML),
        ("nested", NESTED_XML),
        ("cell-inline", CELL_INLINE_XML),
        ("sdt", SDT_XML),
        ("multi-section", MULTI_SECTION_XML),
        ("plain", PLAIN_XML),
        ("page-break", PAGE_BREAK_XML),
        ("table-section", TABLE_SECTION_XML),
        // 缺陷①/②新形态：Fallback 跳过 / 劫持段 / 内联物件段 / 主导样式段
        ("fallback", FALLBACK_XML),
        ("hijack", HIJACK_XML),
        ("drawing", DRAWING_XML),
        ("dominant", DOMINANT_XML),
    ];
    let dir = case_dir("enum-equiv");
    for (name, xml) in fixtures {
        let path = dir.join(format!("{name}.docx"));
        build_docx(&path, xml);
        let (raw, sidecar, xml_str) = DocxRawBackend::default()
            .with_structure_mode(StructureMode::Semantic)
            .parse_with_spans(&path)
            .unwrap();
        let doc = OfficePlugin::default().assemble_into(raw);
        let units = to_translation_units(&doc);
        let slots = slots_from_sidecar(&units, &sidecar, &xml_str);
        assert_eq!(
            slots.len(),
            units.len(),
            "fixture {name}: 每个单元都应按信物寻址到位"
        );
        let slot_texts: Vec<&str> = slots.iter().map(|s| s.text().trim()).collect();
        let unit_texts: Vec<&str> = units.iter().map(|u| u.text.trim()).collect();
        assert_eq!(
            slot_texts, unit_texts,
            "fixture {name}: 发号↔单元流漂移（宁在此响亮失败，不错位写）"
        );
        assert!(
            xml_str[docx_body_close(&xml_str)..].starts_with("</w:body>"),
            "fixture {name}: body_close 应落在 </w:body> 起符"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 信物透传形态（writeback 视角，与解析侧发号测试互补）：段落/标题块
/// 信物原样到块再到单元；表格块信物 = 候选格合并区间，格单元按序拆分
/// 单槽；空段丢弃不占号（后段续号）；翻译单元流与槽位序列逐位对齐。
#[test]
fn source_token_flows_through_blocks_and_units() {
    let dir = case_dir("token-flow");
    let in_path = dir.join("in.docx");
    build_docx(&in_path, TABLE_DOC_XML);

    let (raw, sidecar, _) = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse_with_spans(&in_path)
        .unwrap();
    let doc = OfficePlugin::default().assemble_into(raw);
    let page = &doc.pages[0];
    // TABLE_DOC_XML：段(b0) + 表(b1，4 候选格) + 段(b2)
    let para0 = page.blocks[0].source_token.expect("段落块应带信物");
    let table_token = page.blocks[1].source_token.expect("表格块应带信物");
    let para2 = page.blocks[2].source_token.expect("尾段块应带信物");
    assert_eq!(para0, crate::model::SourceToken { first_slot: 0, slot_count: 1 });
    assert_eq!(table_token, crate::model::SourceToken { first_slot: 1, slot_count: 4 });
    assert_eq!(para2, crate::model::SourceToken { first_slot: 5, slot_count: 1 });

    let units = to_translation_units(&doc);
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        ["p0-b0", "p0-b1-r0c0", "p0-b1-r0c1", "p0-b1-r1c0", "p0-b1-r1c1", "p0-b2"]
    );
    assert_eq!(units[0].source_token, Some(para0));
    assert_eq!(units[5].source_token, Some(para2));
    // 格单元逐个拆分单槽（候选格行主序）
    let cell_tokens: Vec<_> = units[1..5].iter().map(|u| u.source_token).collect();
    assert_eq!(
        cell_tokens,
        vec![
            Some(crate::model::SourceToken { first_slot: 1, slot_count: 1 }),
            Some(crate::model::SourceToken { first_slot: 2, slot_count: 1 }),
            Some(crate::model::SourceToken { first_slot: 3, slot_count: 1 }),
            Some(crate::model::SourceToken { first_slot: 4, slot_count: 1 }),
        ]
    );
    // 槽位表自洽：信物区间全部落在表内
    assert_eq!(sidecar.slots.len(), 6);

    let _ = std::fs::remove_dir_all(&dir);
}

// -------------------------------------------------------------------------
// β 红利兑现金测：Fallback 子树跳过 + 主导 rPr 选举 / TranslationOnly 双路径
// -------------------------------------------------------------------------

/// 缺陷① fixture：正文段含 Choice（DrawingML 文本框）+ Fallback（VML 同
/// 文本镜像）的形状段（解析侧 Fallback 子树已跳过，槽位 span 只含 Choice）。
const FALLBACK_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><mc:AlternateContent><mc:Choice Requires="wps">"#,
    r#"<w:drawing><w:txbxContent><w:p><w:r><w:t>形状文本。</w:t></w:r></w:p></w:txbxContent></w:drawing>"#,
    r#"</mc:Choice><mc:Fallback>"#,
    r#"<w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>形状文本。</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>"#,
    r#"</mc:Fallback></mc:AlternateContent></w:r><w:r><w:t>段落尾文本。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 缺陷② fixture：段首上标角标 run（vertAlign，旧形态劫持源）+ 加粗正文
/// 长 run（主导样式）。
const HIJACK_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t>1</w:t></w:r>"#,
    r#"<w:r><w:rPr><w:b/></w:rPr><w:t>这里是被角标劫持样式的警告正文，字符明显更多。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 缺陷② fixture：含内联图（`w:drawing`）的段落——保真路径考点。
const DRAWING_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:t>图前文本。</w:t></w:r>"#,
    r#"<w:r><w:drawing><wp:inline><a:graphic><a:graphicData><pic:pic/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#,
    r#"<w:r><w:t>图后文本。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 缺陷② fixture：主导 rPr 正文段（短 run 无样式 + 长 run 斜体 12pt = sz
/// 24 半点）——BilingualInline 正文译段主导样式考点。
const DOMINANT_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
    r#"<w:p><w:r><w:t>短</w:t></w:r><w:r><w:rPr><w:i/><w:sz w:val="24"/></w:rPr><w:t>这里是一段明显更长的斜体正文文本，用于赢得主导选举。</w:t></w:r></w:p>"#,
    r#"</w:body></w:document>"#
);

/// 缺陷①金测：Choice+Fallback 同文本的形状段——译文只出现一次；Choice
/// 分支被改写；Fallback 字节原样（跳过 = 不改写）。
#[test]
fn fallback_choice_translated_once_fallback_bytes_untouched() {
    let dir = case_dir("fallback");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, FALLBACK_XML);

    // 单元流只有一段（Fallback 镜像不成第二个位、不重复提取）
    assert_eq!(unit_ids(&in_path), ["p0-b0"]);
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(units[0].text, "形状文本。段落尾文本。");

    write(
        &in_path,
        &out_path,
        &[("p0-b0", "Shape text.")],
        BiStrategy::TranslationOnly,
    );
    let out_xml = entry_str(&out_path, "word/document.xml");

    // 译文恰一次（旧形态：Choice 与 Fallback 的 w:t 都在槽位，同句两
    // 单元、双语输出重复段；新形态只改写 Choice 分支）
    assert_eq!(out_xml.matches("Shape text.").count(), 1);
    // Fallback 分支字节原样：未译镜像 + VML 结构未动（跳过 = 不改写）
    assert!(out_xml.contains(
        r#"<mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>形状文本。</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>"#
    ));
    assert_eq!(
        out_xml.matches("形状文本。").count(),
        1,
        "只剩 Fallback 里的未译镜像"
    );
    // Choice 分支被改写：含 drawing → 保真路径（has_non_text_inline），
    // 首个 w:t（Choice 文本框内）换译文、段落尾 w:t 清空
    assert!(out_xml.contains(
        r#"<w:drawing><w:txbxContent><w:p><w:r><w:t>Shape text.</w:t></w:r></w:p></w:txbxContent></w:drawing>"#
    ));
    assert!(out_xml.contains("<w:t></w:t>"), "段落尾 w:t 清空");
    assert!(!out_xml.contains("xml:space"), "保真路径无边缘空白时零标签改写");

    // 重解析合法：段落文本 = 译文（Fallback 不进文本）
    let got = blocks(&out_path);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].content, "Shape text.");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 缺陷②金测：段首上标角标 run + 加粗正文长 run——快路径整段净荷替换，
/// 译文样式跟随主导 run（vertAlign 劫持根治）。输出段落 = 单个干净 run
/// （主导 rPr 原字节切片 + 恒 preserve 的合成 w:t）；旧形态译文会继承
/// `<w:vertAlign w:val="superscript"/>`（首 w:t 恰在角标 run 里）。
#[test]
fn translation_only_fast_path_rebuilds_payload_with_dominant_rpr() {
    let dir = case_dir("hijack");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, HIJACK_XML);

    // 单元 = 全段文本（角标 + 正文拼接，同一信物）
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units[0].text,
        "1这里是被角标劫持样式的警告正文，字符明显更多。"
    );

    write(
        &in_path,
        &out_path,
        &[("p0-b0", "Bold body translation.")],
        BiStrategy::TranslationOnly,
    );
    let out_xml = entry_str(&out_path, "word/document.xml");

    // 全文档逐字节金测：角标 run 与正文 run 的整段净荷被替换为单个干净
    // run（主导 = 加粗 run 的 rPr 原字节切片；无 pPr → 替换区间 = <w:p>
    // 之后到 </w:p> 之前）
    assert_eq!(
        out_xml,
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
            r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Bold body translation.</w:t></w:r></w:p>"#,
            r#"</w:body></w:document>"#
        ),
        "快路径净荷替换：pPr 原字节 + 单个干净 run（主导 rPr 切片）"
    );
    assert!(!out_xml.contains("vertAlign"), "译文不得继承上下标样式（劫持根治）");

    // 重解析：单段单译文
    let got = blocks(&out_path);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].content, "Bold body translation.");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 缺陷②：含内联图的段落走保真路径——图片字节原样、首 `w:t` 换译文、
/// 其余清空（旧口径；快路径整段替换会毁掉 drawing 结构）。
#[test]
fn translation_only_fidelity_path_keeps_drawing_intact() {
    let dir = case_dir("drawing");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, DRAWING_XML);

    write(
        &in_path,
        &out_path,
        &[("p0-b0", "Tr body.")],
        BiStrategy::TranslationOnly,
    );
    let out_xml = entry_str(&out_path, "word/document.xml");

    // 图字节原样（保真路径不动物件）
    assert!(out_xml.contains(
        r#"<w:drawing><wp:inline><a:graphic><a:graphicData><pic:pic/></a:graphicData></a:graphic></wp:inline></w:drawing>"#
    ));
    // 首 w:t 换译文（无边缘空白 → 不补 preserve，与快路径恒 preserve 相
    // 区隔）；图后 w:t 清空
    assert!(out_xml.contains("<w:t>Tr body.</w:t>"));
    assert!(out_xml.contains("<w:t></w:t>"));
    assert!(!out_xml.contains("xml:space"));

    // 重解析：单段单译文（图不入文本）
    let got = blocks(&out_path);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].content, "Tr body.");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 缺陷②：BilingualInline 正文译段切主导 rPr 切片（口径变化：正文不再
/// 极简无 rPr / 固定 9pt；9pt 只保留在表格格内追加段）。
#[test]
fn inline_append_uses_dominant_rpr_for_body_para() {
    let dir = case_dir("dominant");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(&in_path, DOMINANT_XML);

    write(
        &in_path,
        &out_path,
        &[("p0-b0", "Dominant style translation.")],
        BiStrategy::BilingualInline,
    );
    let out_xml = entry_str(&out_path, "word/document.xml");

    // 原段字节原样 + 追加译段 run = 主导（斜体 12pt）rPr 原字节切片
    assert!(out_xml.contains(
        r#"<w:p><w:r><w:t>短</w:t></w:r><w:r><w:rPr><w:i/><w:sz w:val="24"/></w:rPr><w:t>这里是一段明显更长的斜体正文文本，用于赢得主导选举。</w:t></w:r></w:p>"#
    ));
    assert!(out_xml.contains(
        r#"<w:p><w:r><w:rPr><w:i/><w:sz w:val="24"/></w:rPr><w:t xml:space="preserve">Dominant style translation.</w:t></w:r></w:p>"#
    ));
    // 9pt 只保留在表格格内：全文档无 sz/szCs 18 半点
    assert_eq!(out_xml.matches(r#"<w:sz w:val="18"/>"#).count(), 0);
    assert_eq!(out_xml.matches(r#"<w:szCs w:val="18"/>"#).count(), 0);

    // 重解析：原段 + 译段
    let got = blocks(&out_path);
    assert_eq!(got.len(), 2);
    assert_eq!(
        got[0].content,
        "短这里是一段明显更长的斜体正文文本，用于赢得主导选举。"
    );
    assert_eq!(got[1].content, "Dominant style translation.");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 布局承载元素回归（主管修正缺陷②补）：软 br 与 tab 段落走**保真路径**
/// ——首 w:t 换译、其余清空，`<w:br/>`/`<w:tab/>` 的 run 字节原样存活
/// （快路径整段净荷替换会把它们删掉：多行段落变单行、tab 位丢失）。
#[test]
fn soft_br_and_tab_paragraphs_take_fidelity_path() {
    let dir = case_dir("layout-elems");
    let in_path = dir.join("in.docx");
    let out_path = dir.join("out.docx");
    build_docx(
        &in_path,
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
            r#"<w:p><w:r><w:t>甲乙。</w:t><w:br/><w:t>丙丁。</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t>地址。</w:t></w:r><w:tab/><w:r><w:t>城市。</w:t></w:r></w:p>"#,
            r#"</w:body></w:document>"#
        ),
    );
    // 镜像生产解析（writeback 强制 Semantic）：软 br 的 \n 与 tab 的 \t
    // 是段内占位、不产块（flat 快路径才会按行拆——语义路径一括号一单元）
    let (raw, _, _) = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse_with_spans(&in_path)
        .unwrap();
    let units = to_translation_units(&OfficePlugin::default().assemble(&raw));
    assert_eq!(units.len(), 2, "软 br/tab 是占位不产块");
    let pairs: Vec<crate::emit::TranslationPair> = vec![
        ("p0-b0".to_string(), "EN line.".to_string()).into(),
        ("p0-b1".to_string(), "EN addr.".to_string()).into(),
    ];
    let report =
        writeback_docx(&in_path, &pairs, BiStrategy::TranslationOnly, &out_path).unwrap();
    assert_eq!(report.written, 2);
    let out_xml = entry_str(&out_path, "word/document.xml");
    assert!(out_xml.contains("<w:br/>"), "软 br 字节存活（保真路径）");
    assert!(out_xml.contains("<w:tab/>"), "tab 字节存活（保真路径）");
    assert!(out_xml.contains("EN line."), "译文写入");
    assert!(out_xml.contains("EN addr."), "译文写入");
    let _ = std::fs::remove_dir_all(&dir);
}
