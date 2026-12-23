use super::*;

/// 无 numbering.xml 的提取（带 `w:numPr` 的段落一律无序列表）。
/// 图片节点在这里被丢弃（需要 ZIP 才能解出字节）。
fn parse_items(xml: &str) -> Vec<crate::plugin::RawTextItem> {
    docx_raw_text(xml, &Numbering::default(), &HashMap::new())
        .unwrap()
        .into_iter()
        .filter_map(|n| match n {
            DocxNode::Item(it) => Some(it),
            DocxNode::ImageRids(_) => None,
        })
        .collect()
}

/// 文档序的图片 rid 列表（跳过文本项）。
fn parse_rids(xml: &str) -> Vec<String> {
    docx_raw_text(xml, &Numbering::default(), &HashMap::new())
        .unwrap()
        .into_iter()
        .flat_map(|n| match n {
            DocxNode::ImageRids(rids) => rids,
            DocxNode::Item(_) => Vec::new(),
        })
        .collect()
}

#[test]
fn heading_by_outline_level() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>一级标题</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:outlineLvl w:val="2"/></w:pPr><w:r><w:t>三级标题</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>正文</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items[0].level, Some(1)); // outlineLvl 0 基 → 1 基
    assert_eq!(items[1].level, Some(3));
    assert_eq!(items[2].level, None);
}

#[test]
fn heading_by_paragraph_style() {
    // 与 Python `_docx_para_level` 对齐："heading"/"标题" 命中才算标题，取第一段数字
    for (style, want) in [
        ("Heading1", Some(1)),
        ("heading2", Some(2)),
        ("标题3", Some(3)),
        ("标题", Some(1)),
        ("HeadingX", Some(1)),
        ("heading-4", Some(4)),
        ("Normal", None),
        ("4", None),
    ] {
        assert_eq!(heading_level_from_style(style), want, "style={style}");
    }
}

#[test]
fn paragraph_style_flows_through_document() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>章节</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items[0].text, "章节");
    assert_eq!(items[0].level, Some(2));
}

/// 与 Python fixtures 同构的 numbering.xml：numId 1 → decimal，numId 2 → bullet。
const NUMBERING_XML: &str = concat!(
    r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
    r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum>"#,
    r#"<w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum>"#,
    r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#,
    r#"<w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>"#,
    r#"</w:numbering>"#
);

#[test]
fn numbering_resolves_numfmt() {
    let n = Numbering::parse(NUMBERING_XML);
    assert!(n.is_ordered("1", "0"), "decimal → 有序");
    assert!(!n.is_ordered("2", "0"), "bullet → 无序");
    assert!(!n.is_ordered("9", "0"), "未定义 numId → 无序");
    assert!(!n.is_ordered("2", "1"), "未定义 ilvl → 无序");
}

#[test]
fn numbering_missing_numfmt_defaults_bullet() {
    let xml = concat!(
        r#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"/></w:abstractNum>"#,
        r#"<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#,
        r#"</w:numbering>"#
    );
    // Python：无 numFmt 视作 "bullet"
    assert!(!Numbering::parse(xml).is_ordered("1", "0"));
}

#[test]
fn numpr_paragraph_becomes_list() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>编号第一项</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>要点A</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>正文</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let numbering = Numbering::parse(NUMBERING_XML);
    let items = docx_raw_text(xml, &numbering, &HashMap::new())
        .unwrap()
        .into_iter()
        .filter_map(|n| match n {
            DocxNode::Item(it) => Some(it),
            DocxNode::ImageRids(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(items[0].list, Some(true)); // decimal
    assert_eq!(items[0].level, None);
    assert_eq!(items[1].list, Some(false)); // bullet
    assert_eq!(items[2].list, None); // 普通段落
}

/// numbering.xml 缺失：带 numPr 仍是列表，但一律无序（对齐 Python `numbering is None`）。
#[test]
fn numpr_without_numbering_is_unordered() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>项</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items[0].list, Some(false));
}

/// 标题优先：标题段落即使带 numPr 也只算标题（对齐 Python `_para` 的判定顺序）。
#[test]
fn heading_wins_over_numpr() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>带编号的标题目录</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let numbering = Numbering::parse(NUMBERING_XML);
    let items = docx_raw_text(xml, &numbering, &HashMap::new())
        .unwrap()
        .into_iter()
        .filter_map(|n| match n {
            DocxNode::Item(it) => Some(it),
            DocxNode::ImageRids(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(items[0].level, Some(2));
    assert_eq!(items[0].list, None);
}

/// 空 `<w:numPr/>`（无 numId）：Python 仍判为列表，无序。
#[test]
fn empty_numpr_is_unordered_list() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:numPr/></w:pPr><w:r><w:t>项</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items[0].list, Some(false));
}

/// 表格单元格内的段落不参与列表判定（单元格只保留文本）。
#[test]
fn table_cell_numpr_is_not_list() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>格</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"</w:body>"#
    );
    let numbering = Numbering::parse(NUMBERING_XML);
    let items = docx_raw_text(xml, &numbering, &HashMap::new())
        .unwrap()
        .into_iter()
        .filter_map(|n| match n {
            DocxNode::Item(it) => Some(it),
            DocxNode::ImageRids(_) => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(items[0].text, "格");
    assert_eq!(items[0].list, None);
    assert_eq!(items[0].level, None);
}

/// pPr 里带 rPr 等非标题子节点时，深度必须平衡（不能提前跳出段落）。
#[test]
fn ppr_with_nested_props_keeps_text() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:rPr><w:b/></w:rPr><w:jc w:val="center"/></w:pPr>"#,
        r#"<w:r><w:t>居中正文</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>下一段</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].text, "居中正文");
    assert_eq!(items[0].level, None);
    assert_eq!(items[1].text, "下一段");
}

#[test]
fn test_para_simple() {
    let xml = r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
</w:body>"#;
    let items = parse_items(xml);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].text, "Hello");
}

#[test]
fn test_para_tab_br() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"  <w:p><w:r><w:t>a</w:t></w:r><w:tab/><w:r><w:t>b</w:t></w:r><w:br/><w:r><w:t>c</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].text, "a\tb\nc");
}

#[test]
fn test_simple_table() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"  <w:tbl>"#,
        r#"    <w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"  </w:tbl>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].text, "A,B"); // 展开文本（页文本层）
    let table = items[0].table.as_ref().expect("表格项应带行列结构");
    assert_eq!(table.rows, vec![vec!["A".to_string(), "B".to_string()]]);
    assert_eq!(items[0].level, None); // 表格不是标题
    assert_eq!(items[0].list, None);
}

#[test]
fn test_nested_table() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"  <w:tbl>"#,
        r#"    <w:tr>"#,
        r#"      <w:tc><w:p><w:r><w:t>X</w:t></w:r></w:p></w:tc>"#,
        r#"      <w:tc>"#,
        r#"        <w:p><w:r><w:t>Y</w:t></w:r></w:p>"#,
        r#"        <w:tbl>"#,
        r#"          <w:tr><w:tc><w:p><w:r><w:t>innerA</w:t></w:r></w:p></w:tc>"#,
        r#"               <w:tc><w:p><w:r><w:t>innerB</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"        </w:tbl>"#,
        r#"      </w:tc>"#,
        r#"    </w:tr>"#,
        r#"  </w:tbl>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 1);
    assert!(items[0].text.contains("innerA"));
    assert!(items[0].text.contains("innerB"));
    // 嵌套表按 Python `_docx_cell_text` 口径并入单元格文本（不产出第二个表格项）
    let rows = &items[0].table.as_ref().unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][0], "X");
    assert_eq!(rows[0][1], "Y\ninnerA,innerB");
}

/// 段落与表格混排时顺序保持（表格项夹在段落项之间）。
#[test]
fn table_keeps_document_order() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:t>前</w:t></w:r></w:p>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:p><w:r><w:t>后</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].text, "前");
    assert!(items[1].table.is_some());
    assert_eq!(items[2].text, "后");
}

/// `w:t` 内的空白有意义（Python 逐 `w:t` 取文本）；XML 缩进空白不进正文。
#[test]
fn wt_whitespace_is_meaningful() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        "\n  ",
        r#"<w:p>"#,
        "\n    ",
        r#"<w:r><w:t>Hello</w:t></w:r>"#,
        "\n    ",
        r#"<w:r><w:t xml:space="preserve"> </w:t></w:r>"#,
        "\n    ",
        r#"<w:r><w:t>World</w:t></w:r>"#,
        "\n  ",
        r#"</w:p>"#,
        "\n",
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].text, "Hello World");
}

/// 不间断连字符 → `-`（Python `_docx_para_text` 的 W_NBH 分支）。
#[test]
fn no_break_hyphen_renders_dash() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:t>anti</w:t><w:noBreakHyphen/><w:t>virus</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items[0].text, "anti-virus");
}

#[test]
fn test_multi_para() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"  <w:p><w:r><w:t>Para1</w:t></w:r></w:p>"#,
        r#"  <w:p><w:r><w:t>Para2</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].text, "Para1");
    assert_eq!(items[1].text, "Para2");
}

/// reader 迁移 smoke：现场造一个最小 docx，走完整 ZIP → 事件流路径。
///
/// 纯函数测试覆盖不到 `name().local_name()` 与显式 `escape::unescape`，
/// 这里用一个真实 zip 包证明事件解析没被改坏（含实体 `&amp;` 解码）。
#[test]
fn smoke_parse_minimal_docx_zip() {
    use std::io::Write;

    const DOCUMENT_XML: &str = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:body>"#,
        r#"<w:p><w:r><w:t>Smoke 文本</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>a &amp; b</w:t></w:r></w:p>"#,
        r#"</w:body></w:document>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_docx_smoke");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("min.docx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", opts).unwrap();
        zw.write_all(DOCUMENT_XML.as_bytes()).unwrap();
        zw.finish().unwrap();
    }

    let raw = DocxRawBackend::default()
        .parse(&path)
        .unwrap();
    // 该文件没有任何结构信号 → 默认 `auto` 会走 raw 快路径；本用例
    // 要验的是事件解析，所以另用显式 `semantic` 对照产项
    let sem = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse(&path)
        .unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(raw.pages.len(), 1);
    // raw 仍产项（图片位置要靠 items 承载），组装侧按行产 Paragraph 块、文本走 flat_text
    assert_eq!(raw.pages[0].items.len(), 2);
    assert_eq!(raw.pages[0].flat_text.as_deref(), Some("Smoke 文本\na & b"));
    assert_eq!(sem.pages[0].items.len(), 2);
    assert_eq!(sem.pages[0].items[0].text, "Smoke 文本");
    assert_eq!(sem.pages[0].items[1].text, "a & b");
}

/// 极简 docx（纯 `w:p`/`w:t` 段落，零结构信号）端到端：默认 `auto` 判非语义
/// 走快路径 → 组装层按行产 `Paragraph` 块 → `to_translation_units` 非空。
///
/// 痛点验收：程序生成物 / pandoc 极简输出这类 docx（七信号全无）曾因快路径
/// 零块被翻译/RAG 消费者报"文档无可翻译文本单元"。
#[test]
fn minimal_plain_docx_yields_paragraph_blocks_and_translation_units() {
    use std::io::Write;

    const DOCUMENT_XML: &str = concat!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
        r#"<w:p><w:r><w:t>第一段正文</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>Second paragraph</w:t></w:r></w:p>"#,
        r#"<w:p><w:r><w:t>第三段正文</w:t></w:r></w:p>"#,
        r#"</w:body></w:document>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_docx_minimal_plain");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plain.docx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", opts).unwrap();
        zw.write_all(DOCUMENT_XML.as_bytes()).unwrap();
        zw.finish().unwrap();
    }

    // 七信号全无 → 默认 auto 走快路径（flat_text 有值、items 不产结构判定）
    let raw = DocxRawBackend::default()
        .parse(&path)
        .unwrap();
    std::fs::remove_file(&path).ok();
    assert!(
        raw.pages[0].flat_text.is_some(),
        "零信号极简 docx 应走快路径"
    );

    use crate::plugin::FormatPlugin;
    let doc = crate::backends::office::OfficePlugin::default().assemble(&raw);
    let page = &doc.pages[0];
    assert_eq!(page.blocks.len(), 3);
    assert!(
        page.blocks
            .iter()
            .all(|b| b.kind == crate::model::BlockKind::Paragraph),
        "快路径只产纯段落块"
    );
    assert_eq!(page.blocks[1].content, "Second paragraph");
    assert_eq!(page.text, "第一段正文\nSecond paragraph\n第三段正文");
    // 痛点验收：极简 docx 必须产翻译单元
    let units = crate::emit::to_translation_units(&doc);
    assert_eq!(units.len(), 3, "极简 docx 必须产翻译单元");
    assert_eq!(units[1].text, "Second paragraph");
}

/// 区域部件（页眉/页脚/脚注）：只在 opt-in 时解析，且输出顺序固定为
/// header → footer → footnote（与 Python `_DOCX_REGION_KINDS` 一致）。
///
/// rels 里故意把 footer 排在 header 前面：顺序必须由 kind 优先级决定，
/// 不能被 rels 文档序带偏，否则两侧 Note 块次序会对不上。
#[test]
fn regions_follow_fixed_kind_order() {
    use std::io::Write;

    const DOCUMENT_XML: &str = concat!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:body><w:p><w:r><w:t>正文</w:t></w:r></w:p></w:body></w:document>"#
    );
    const RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/>"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>"#,
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/>"#,
        r#"</Relationships>"#
    );
    const HEADER: &str = concat!(
        r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:t>页眉内容</w:t></w:r></w:p></w:hdr>"#
    );
    const FOOTER: &str = concat!(
        r#"<w:ftr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:t>页脚内容</w:t></w:r></w:p></w:ftr>"#
    );
    // 脚注部件里 separator/continuationSeparator 没有文本 → 必须被空段过滤掉
    const FOOTNOTES: &str = concat!(
        r#"<w:footnotes xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:footnote w:type="separator" w:id="0"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>"#,
        r#"<w:footnote w:id="1"><w:p><w:r><w:t>脚注文本</w:t></w:r></w:p></w:footnote>"#,
        r#"</w:footnotes>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_docx_regions");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("regions.docx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("word/document.xml", DOCUMENT_XML),
            ("word/_rels/document.xml.rels", RELS),
            ("word/header1.xml", HEADER),
            ("word/footer1.xml", FOOTER),
            ("word/footnotes.xml", FOOTNOTES),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }

    let p = &path;
    // 该 fixture 正文无结构信号 → 默认 auto 走 raw（不产项），但区域照旧解析：
    // 正好覆盖「raw + include_regions」这个 Python 也会走到的组合
    let with_regions = DocxRawBackend::new(true).parse(p).unwrap();
    let default = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse(p)
        .unwrap();
    std::fs::remove_file(&path).ok();

    // 默认关：连解析都不做（docs 里也不该出现区域文本）
    assert!(default.pages[0].regions.is_empty());
    assert_eq!(default.pages[0].items.len(), 1);

    let regions = &with_regions.pages[0].regions;
    let got: Vec<(&str, &str)> = regions
        .iter()
        .map(|r| (r.kind.as_str(), r.text.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("header", "页眉内容"),
            ("footer", "页脚内容"),
            ("footnote", "脚注文本")
        ]
    );
    // 区域不进 items（正文口径不受开关影响）；raw 下正文只靠 flat_text 出文本
    assert_eq!(with_regions.pages[0].items.len(), 1);
    assert_eq!(with_regions.pages[0].items[0].text, "正文");
    assert!(with_regions.pages[0].flat_text.is_some());
}

/// 批注（`word/comments.xml`）走同一条区域通道：`kind = "comment"`，排在四种既有
/// 区域之后，`--include-regions` 时由组装层变成 `BlockKind::Note` 块。
///
/// 三个坑一起验：① `commentsExtended.xml` 的 rel Type 也以 `/comments` 开头，
/// 不能用 `contains` 匹配（否则会多读一个没有 `w:p` 的部件）；② 只有
/// `w:annotationRef` 的空批注必须被过滤；③ 批注作者/日期不进文本。
#[test]
fn comments_become_regions_of_kind_comment() {
    use std::io::Write;

    const DOCUMENT_XML: &str = concat!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:body><w:p><w:r><w:t>正文</w:t></w:r></w:p></w:body></w:document>"#
    );
    const RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/>"#,
        r#"<Relationship Id="rId2" Type="http://schemas.microsoft.com/office/2011/relationships/commentsExtended" Target="commentsExtended.xml"/>"#,
        r#"</Relationships>"#
    );
    const COMMENTS: &str = concat!(
        r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:comment w:id="1" w:author="张三" w:date="2026-10-28T10:00:00Z">"#,
        r#"<w:p><w:r><w:annotationRef/></w:r><w:r><w:t>这里要改</w:t></w:r></w:p></w:comment>"#,
        r#"<w:comment w:id="2" w:author="李四"><w:p><w:r><w:annotationRef/></w:r></w:p></w:comment>"#,
        r#"</w:comments>"#
    );
    // 干扰项：内容模型是 comment id 映射，没有任何 `w:p`
    const COMMENTS_EXTENDED: &str = concat!(
        r#"<w15:commentsEx xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml">"#,
        r#"<w15:commentEx w15:paraId="00000001" w15:done="0"/>"#,
        r#"</w15:commentsEx>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_docx_comments");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("comments.docx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("word/document.xml", DOCUMENT_XML),
            ("word/_rels/document.xml.rels", RELS),
            ("word/comments.xml", COMMENTS),
            ("word/commentsExtended.xml", COMMENTS_EXTENDED),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }

    let p = &path;
    let with_regions = DocxRawBackend::new(true).parse(p).unwrap();
    let without = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Semantic)
        .parse(p)
        .unwrap();
    std::fs::remove_file(&path).ok();

    // 默认关：不解析批注
    assert!(without.pages[0].regions.is_empty());

    let got: Vec<(&str, &str)> = with_regions.pages[0]
        .regions
        .iter()
        .map(|r| (r.kind.as_str(), r.text.as_str()))
        .collect();
    // 只有一条：空批注被过滤，`commentsExtended` 没被当成批注部件
    assert_eq!(got, [("comment", "这里要改")]);
    // 批注不进正文
    assert_eq!(with_regions.pages[0].items[0].text, "正文");
}

/// `raw` 快路径：标题/列表/表格全部压平为行文本（`flat_text`，组装层按行产
/// 纯 `Paragraph` 块）；`auto` 因 `Heading1` 命中 probe 而仍走 semantic
/// （对齐 Python `_DOCX_PROBE` 同源判据）。
#[test]
fn raw_mode_flattens_to_text_only() {
    use std::io::Write;

    const DOCUMENT_XML: &str = concat!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>第一章</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>要点</w:t></w:r></w:p>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>甲</w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:p><w:r><w:t>乙</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t>丙</w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:p><w:r><w:t>丁</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:p><w:r><w:t>正文</w:t></w:r></w:p>"#,
        r#"</w:body></w:document>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_docx_raw");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("raw.docx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", opts).unwrap();
        zw.write_all(DOCUMENT_XML.as_bytes()).unwrap();
        zw.finish().unwrap();
    }
    let p = path.clone();

    let raw = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Raw)
        .parse(&p)
        .unwrap();
    let auto = DocxRawBackend::default().parse(&p).unwrap();
    std::fs::remove_file(&path).ok();

    // raw：页文本按 "\n" 拼接，表格行内 "," 行间 "\n"
    // （items 仍在；`flat_text` 有值时 assemble 按行产纯 Paragraph 块）
    let page = &raw.pages[0];
    assert_eq!(page.items.len(), 4);
    assert_eq!(
        page.flat_text.as_deref(),
        Some("第一章\n要点\n甲,乙\n丙,丁\n正文")
    );
    // auto：文档里有 Heading1 → probe 命中 → 仍是全结构
    assert!(
        auto.pages[0].flat_text.is_none(),
        "auto 命中结构信号走 semantic"
    );
    assert_eq!(auto.pages[0].items.len(), 4);
    assert_eq!(auto.pages[0].items[0].level, Some(1));
    assert_eq!(auto.pages[0].items[1].list, Some(false));
    assert!(auto.pages[0].items[2].table.is_some());
}

/// 文档序的图片 rid：段落里的 blip 与表格里的 blip 都按出现顺序收集，
/// 且同一元素内的重复引用只算一次（对齐 Python `_blip_rids` 的 `v not in rids`）。
#[test]
fn image_rids_keep_document_order() {
    let xml = concat!(
        r#"<w:body>"#,
        r#"<w:p><w:r><w:t>前</w:t></w:r>"#,
        r#"<w:r><w:drawing><a:blip r:embed="rId1"/><a:blip r:embed="rId1"/></w:drawing></w:r></w:p>"#,
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>格</w:t></w:r>"#,
        r#"<w:r><w:drawing><a:blip r:embed="rId2"/></w:drawing></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:p><w:r><w:drawing><v:imagedata r:id="rId3"/></w:drawing></w:r></w:p>"#,
        r#"</w:body>"#
    );
    assert_eq!(parse_rids(xml), vec!["rId1", "rId2", "rId3"]);
}

fn png_bytes(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend_from_slice(&[0, 0, 0, 13]);
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v
}

/// 一段带内嵌图的段落（`r:embed` 指向 rels 里的图片关系）。
fn para_with_image(text: &str, rid: &str) -> String {
    format!(
        concat!(
            r#"<w:p><w:r><w:t>{text}</w:t></w:r>"#,
            r#"<w:r><w:drawing><wp:inline><a:graphic><a:graphicData>"#,
            r#"<pic:pic><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill></pic:pic>"#,
            r#"</a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
        ),
        text = text,
        rid = rid
    )
}

/// 内嵌图（`ocr_images`）：
/// * 图片项落在**同段落文本项之后**（Python `items.append(("image", im))`）；
/// * 整篇一个去重域——同一 media 第二次引用不再产项；
/// * 装饰图（`min(w,h) < 50`）不进项，但**已占去重名额**；
/// * 默认关（不读字节）；raw 模式即便开了也不出图（Python 快路径直接 return），
///   只有 `raw + include_regions`（落回慢路径）才收集。
#[test]
fn images_respect_position_dedup_and_filters() {
    use std::io::Write;

    const RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/pic1.png"/>"#,
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/tiny.png"/>"#,
        r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/pic2.png"/>"#,
        r#"</Relationships>"#
    );
    let document = format!(
        concat!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#,
            r#"{}"#, // 图前 + pic1
            r#"{}"#, // 图后 + pic1（重复 → 去重）
            r#"{}"#, // tiny（20×20 → 过滤）
            r#"{}"#, // pic2
            r#"</w:body></w:document>"#
        ),
        para_with_image("图前", "rId1"),
        para_with_image("图后", "rId1"),
        para_with_image("", "rId2"),
        para_with_image("", "rId3"),
    );

    let dir = std::env::temp_dir().join("docparser_office_docx_images");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("images.docx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("word/document.xml", opts).unwrap();
        zw.write_all(document.as_bytes()).unwrap();
        zw.start_file("word/_rels/document.xml.rels", opts).unwrap();
        zw.write_all(RELS.as_bytes()).unwrap();
        zw.start_file("word/media/pic1.png", opts).unwrap();
        zw.write_all(&png_bytes(120, 80)).unwrap();
        zw.start_file("word/media/tiny.png", opts).unwrap();
        zw.write_all(&png_bytes(20, 20)).unwrap();
        zw.start_file("word/media/pic2.png", opts).unwrap();
        zw.write_all(&png_bytes(64, 64)).unwrap();
        zw.finish().unwrap();
    }
    let p = path.clone();

    let on = DocxRawBackend::default()
        .with_ocr_images(true)
        .parse(&p)
        .unwrap();
    let off = DocxRawBackend::default().parse(&p).unwrap();
    let raw = DocxRawBackend::default()
        .with_structure_mode(StructureMode::Raw)
        .with_ocr_images(true)
        .parse(&p)
        .unwrap();
    let raw_regions = DocxRawBackend::new(true)
        .with_structure_mode(StructureMode::Raw)
        .with_ocr_images(true)
        .parse(&p)
        .unwrap();
    std::fs::remove_file(&path).ok();

    let items = &on.pages[0].items;
    let kinds: Vec<&str> = items
        .iter()
        .map(|i| if i.image.is_some() { "image" } else { "text" })
        .collect();
    assert_eq!(kinds, ["text", "image", "text", "image"]);
    assert_eq!(items[0].text, "图前");
    assert_eq!(items[2].text, "图后");
    let first = items[1].image.as_ref().expect("第一张图");
    assert_eq!(first.ext, "png");
    assert_eq!(first.px, Some((120, 80)));
    assert_eq!(first.data, png_bytes(120, 80));
    assert_eq!(items[3].image.as_ref().unwrap().px, Some((64, 64)));

    // 组装层：Page.images 两张 + 两个空 content 的 Image 块，图片不进页文本
    let doc = crate::backends::office::assemble(&on, &crate::backends::office::OfficeOptions::default());
    let page = &doc.pages[0];
    assert_eq!(page.images.len(), 2);
    assert_eq!(
        page.images[0].dedup_key.as_deref(),
        Some(crate::backends::office::image::dedup_key(&png_bytes(120, 80)).as_str())
    );
    assert!(page.images[0].data.is_empty(), "字节不落 IR");
    let block_kinds: Vec<_> = page.blocks.iter().map(|b| b.kind).collect();
    assert_eq!(
        block_kinds,
        [
            crate::model::BlockKind::Paragraph,
            crate::model::BlockKind::Image,
            crate::model::BlockKind::Paragraph,
            crate::model::BlockKind::Image,
        ]
    );
    assert_eq!(page.blocks[1].content, "");
    assert_eq!(page.text, "图前\n\n图后");

    // 默认关：只有文本项
    assert_eq!(off.pages[0].items.len(), 2);
    assert!(off.pages[0].items.iter().all(|i| i.image.is_none()));

    // raw：Python 快路径不收集图片；开了 include_regions 才落回慢路径
    assert!(raw.pages[0].images.is_empty());
    assert!(raw.pages[0].items.iter().all(|i| i.image.is_none()));
    assert_eq!(raw.pages[0].flat_text.as_deref(), Some("图前\n图后"));
    assert_eq!(
        raw_regions
            .pages
            .iter()
            .flat_map(|pg| pg.items.iter())
            .filter(|i| i.image.is_some())
            .count(),
        2
    );
}

/// 信物发号形态（影子割接的解析侧验收）：普通段 / 标题 / 空段丢弃 /
/// 表格格合并（slot_count>1）/ sdt 续号，逐项断言 token 形态与槽位表
/// 内容——发号规则 = item 发射序（见 [`DocxSlotSidecar`] 文档）。
#[test]
fn source_token_issuance_shapes() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        // 槽0：普通段
        r#"<w:p><w:r><w:t>普通段落。</w:t></w:r></w:p>"#,
        // 槽1：标题段（pPr span 记录）
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>标题。</w:t></w:r></w:p>"#,
        // 空段：不进 items、不占号
        r#"<w:p><w:pPr/></w:p>"#,
        // 槽2..4：表格两项候选格（第二行首格空 → 丢弃；共 2 格 slot_count=2）
        r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>甲格</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t xml:space="preserve"> </w:t></w:r></w:p></w:tc>"#,
        r#"<w:tc><w:p><w:r><w:t>乙格</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        // 槽4：sdt 内段落续号
        r#"<w:sdt><w:sdtContent><w:p><w:r><w:t>控件段落。</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
        r#"</w:body>"#
    );
    let (nodes, sidecar) =
        docx_raw_text_with_slots(xml, &Numbering::default(), &HashMap::new(), true).unwrap();

    // item 序 = [普通段, 标题, 表格, sdt 段]；信物按序发号
    let tokens: Vec<_> = nodes
        .iter()
        .filter_map(|n| match n {
            DocxNode::Item(it) => Some(it.source_token),
            _ => None,
        })
        .collect();
    assert_eq!(
        tokens,
        vec![
            Some(SourceToken { first_slot: 0, slot_count: 1 }),
            Some(SourceToken { first_slot: 1, slot_count: 1 }),
            Some(SourceToken { first_slot: 2, slot_count: 2 }), // 两候选格合并
            Some(SourceToken { first_slot: 4, slot_count: 1 }),
        ]
    );

    // 槽位表内容：段落文本未 trim、格槽位 trim 非空、空段/空格不占号
    assert_eq!(sidecar.slots.len(), 5);
    match &sidecar.slots[0] {
        DocxSlot::Para(p) => {
            assert_eq!(p.text, "普通段落。");
            assert!(p.ppr.is_none());
            assert_eq!(p.text_spans.len(), 1);
            assert!(xml[p.start..p.end].contains("普通段落。"));
        }
        _ => panic!("槽0 应为段落位"),
    }
    match &sidecar.slots[1] {
        DocxSlot::Para(p) => {
            let (s, e) = p.ppr.expect("标题段应记录 pPr span");
            assert_eq!(&xml[s..e], r#"<w:pPr><w:pStyle w:val="Heading1"/></w:pPr>"#);
        }
        _ => panic!("槽1 应为段落位"),
    }
    match &sidecar.slots[2] {
        DocxSlot::Cell(c) => {
            assert_eq!(c.text, "甲格");
            assert_eq!(c.paras.len(), 1);
            assert!(!c.has_nested_table);
            assert!(xml[c.start..c.end].contains("甲格"));
        }
        _ => panic!("槽2 应为格位"),
    }
    match &sidecar.slots[3] {
        DocxSlot::Cell(c) => assert_eq!(c.text, "乙格"),
        _ => panic!("槽3 应为格位"),
    }
    match &sidecar.slots[4] {
        DocxSlot::Para(p) => assert_eq!(p.text, "控件段落。"),
        _ => panic!("槽4 应为段落位"),
    }

    // 图片项不发号：表格后跟 ImageRids 节点不影响上述计数（上面 token 序
    // 已隐式验证——表格项之后的 sdt 段仍从 4 续号）
}

// -------------------------------------------------------------------------
// 缺陷①/②采集测试：Fallback 子树跳过 + 主导 rPr 选举 + 槽位超集字段
// -------------------------------------------------------------------------

/// 单段文档 → 该段的段落槽位（缺陷①/②采集断言的便捷入口）。
fn solo_para_slot(xml: &str) -> DocxParaSlot {
    let (_, sidecar) =
        docx_raw_text_with_slots(xml, &Numbering::default(), &HashMap::new(), true).unwrap();
    match sidecar.slots.into_iter().next() {
        Some(DocxSlot::Para(p)) => p,
        other => panic!("应有且仅有一个段落槽位，得到 {other:?}"),
    }
}

/// 缺陷①：`mc:Fallback` 子树整树跳过——Choice 分支文本照常提取，Fallback
/// 的同内容 VML 镜像不进文本、不进信物 span（文本与发号同步跳过）。
#[test]
fn fallback_subtree_skipped_from_text_and_spans() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r>"#,
        r#"<mc:AlternateContent><mc:Choice Requires="wps">"#,
        r#"<w:drawing><w:txbxContent><w:p><w:r><w:t>Choice 文本甲。</w:t></w:r></w:p></w:txbxContent></w:drawing>"#,
        r#"</mc:Choice>"#,
        r#"<mc:Fallback>"#,
        r#"<w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Fallback 镜像乙。</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>"#,
        r#"</mc:Fallback></mc:AlternateContent>"#,
        r#"</w:r><w:r><w:t>段落尾。</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 1, "Fallback 镜像不得成段");
    assert_eq!(items[0].text, "Choice 文本甲。段落尾。");
    assert!(!items[0].text.contains("镜像"), "镜像文本不得进单元流");

    let slot = solo_para_slot(xml);
    // 文本与信物 span 同步跳过：text_spans 只含 Choice 的 w:t 与段落尾 w:t
    assert_eq!(slot.text_spans.len(), 2);
    assert_eq!(slot.text, "Choice 文本甲。段落尾。");
    // Choice 分支带 w:drawing → 回写保真路径判据为 true（Fallback 里的
    // w:pict 已随子树跳过，不影响判据——drawing 已足以触发）
    assert!(slot.has_non_text_inline);
}

/// 缺陷①：自闭合 `<mc:Fallback/>` 是 Empty 事件，不触发整树跳过（免疫）。
#[test]
fn fallback_self_closing_is_ignored() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:t>前后文本。</w:t></w:r><mc:Fallback/></w:p>"#,
        r#"</w:body>"#
    );
    let items = parse_items(xml);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].text, "前后文本。");
}

/// 缺陷②：主导 rPr 选举——可见字符占比最高的 run 胜出。
#[test]
fn dominant_rpr_elects_longest_run() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:t>短</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:b/></w:rPr><w:t>这里是最长的加粗正文内容。</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:i/></w:rPr><w:t>斜体次长。</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let slot = solo_para_slot(xml);
    let (s, e) = slot.dominant_rpr_span.expect("最长 run 带 rPr 应当选");
    assert_eq!(&xml[s..e], "<w:rPr><w:b/></w:rPr>");
}

/// 缺陷②：上下标 run（`w:vertAlign`）不参选——即便它字符最多（劫持场景：
/// 段首上标角标 ¹ 不得把 vertAlign 继承给整段译文）。
#[test]
fn dominant_rpr_excludes_vert_align_runs() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t>1234567890</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:b/></w:rPr><w:t>正文。</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let slot = solo_para_slot(xml);
    let (s, e) = slot.dominant_rpr_span.expect("非上标 run 应当选");
    assert_eq!(&xml[s..e], "<w:rPr><w:b/></w:rPr>", "上标 run 不得当选");
}

/// 缺陷②：`w:pPr` 内的 rPr（段落标记 rPr）不参选——只认 run 直属
/// （结构性保证：pPr 子树由 para_props 整树消费，不进段落事件循环）。
#[test]
fn dominant_rpr_ignores_ppr_internal_rpr() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:rPr><w:b/><w:sz w:val="40"/></w:rPr></w:pPr>"#,
        r#"<w:r><w:rPr><w:i/></w:rPr><w:t>正文文字若干。</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let slot = solo_para_slot(xml);
    let (s, e) = slot.dominant_rpr_span.expect("run 直属 rPr 应当选");
    assert_eq!(&xml[s..e], "<w:rPr><w:i/></w:rPr>", "pPr 内 rPr 不入选举");
}

/// 缺陷②：无 rPr 的 run 字符最多时 dominant = None（口径：缺省样式即主导
/// 样式）→ 快路径译文 run 不带 rPr 切片。
#[test]
fn dominant_rpr_none_when_default_run_wins() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>短</w:t></w:r>"#,
        r#"<w:r><w:t>不带样式的正文明显更长，应当胜出。</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let slot = solo_para_slot(xml);
    assert!(
        slot.dominant_rpr_span.is_none(),
        "无 rPr run 胜出 → dominant = None（若误选带 rPr 短 run 会得 Some）"
    );
}

/// 缺陷②：字符数平手取文档序先者（确定性口径）。
#[test]
fn dominant_rpr_tie_takes_first() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>甲乙丙丁</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:i/></w:rPr><w:t>戊己庚辛</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let slot = solo_para_slot(xml);
    let (s, e) = slot.dominant_rpr_span.expect("平手仍应有一者当选");
    assert_eq!(&xml[s..e], "<w:rPr><w:b/></w:rPr>", "平手取先者");
}

/// 缺陷②采集：has_non_text_inline 判据——drawing / fldSimple 命中；布局
/// 承载元素（tab、软 br、分页 br、noBreakHyphen）全部命中（提取里是
/// \t/\n 占位、渲染里是布局——快路径整段替换会删掉：软换行变单行、
/// 丢 tab/丢分页）；纯文本不命中（唯一快路径形态）。
#[test]
fn has_non_text_inline_detection() {
    let wrap = |inner: &str| {
        format!(
            r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:p>{inner}</w:p></w:body>"#
        )
    };
    for (inner, why) in [
        (
            r#"<w:r><w:t>甲</w:t></w:r><w:r><w:drawing><a:blip r:embed="rId1"/></w:drawing></w:r>"#,
            "drawing",
        ),
        (
            r#"<w:fldSimple w:instr=" X "><w:r><w:t>甲乙丙。</w:t></w:r></w:fldSimple>"#,
            "fldSimple",
        ),
        (
            r#"<w:r><w:br w:type="page"/></w:r><w:r><w:t>甲乙丙。</w:t></w:r>"#,
            "分页 br",
        ),
    ] {
        let slot = solo_para_slot(&wrap(inner));
        assert!(slot.has_non_text_inline, "{why} 应判为内联物件");
    }
    let slot = solo_para_slot(&wrap(r#"<w:r><w:t>甲乙丙丁。</w:t></w:r>"#));
    assert!(!slot.has_non_text_inline, "纯文本不应命中（快路径）");
    // 布局承载元素（主管修正）：提取里是 \t/\n 占位、渲染里是布局——
    // 与内联物件同判，快路径整段净荷替换会删掉它们
    for (inner, why) in [
        (r#"<w:r><w:t>甲乙。</w:t><w:br/><w:t>丙丁。</w:t></w:r>"#, "软 br"),
        (
            r#"<w:r><w:t>甲乙。</w:t></w:r><w:tab/><w:r><w:t>丙丁。</w:t></w:r>"#,
            "tab",
        ),
    ] {
        let slot = solo_para_slot(&wrap(inner));
        assert!(slot.has_non_text_inline, "{why} 应判为布局承载");
    }
}

/// 缺陷②采集：wt_spans = `w:t` 完整元素区间；inner_content = pPr 之后到
/// `</w:p>` 起符（无 pPr = 开始标签之后）——快路径整段替换区间。
#[test]
fn wt_spans_and_inner_content_capture() {
    let xml = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>甲</w:t></w:r><w:r><w:t>乙</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let slot = solo_para_slot(xml);
    assert_eq!(slot.wt_spans.len(), 2);
    let (s, e) = slot.wt_spans[0];
    assert_eq!(&xml[s..e], "<w:t>甲</w:t>", "wt span = 完整 w:t 元素");
    let (s, e) = slot.wt_spans[1];
    assert_eq!(&xml[s..e], "<w:t>乙</w:t>");
    let (s, e) = slot.inner_content;
    assert_eq!(
        &xml[s..e],
        r#"<w:r><w:t>甲</w:t></w:r><w:r><w:t>乙</w:t></w:r>"#,
        "净荷 = pPr 之后到 </w:p> 起符"
    );

    // 无 pPr：净荷起点 = `<w:p>` 开始标签之后
    let xml2 = concat!(
        r#"<w:body xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">"#,
        r#"<w:p><w:r><w:t>全净荷。</w:t></w:r></w:p>"#,
        r#"</w:body>"#
    );
    let slot = solo_para_slot(xml2);
    assert!(slot.ppr.is_none());
    let (s, e) = slot.inner_content;
    assert_eq!(&xml2[s..e], r#"<w:r><w:t>全净荷。</w:t></w:r>"#);
}

// ---------------------------------------------------------------------------
// docforge 补丁测试：styles.xml 中文数字 styleId → 标题层级
// ---------------------------------------------------------------------------

mod styles_map_tests {
    use super::super::*;

    #[test]
    fn styles_map_from_names() {
        let xml = r#"<?xml version="1.0"?>
<w:styles xmlns:w="urn:x">
  <w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/><w:basedOn w:val="a"/></w:style>
  <w:style w:type="paragraph" w:styleId="2"><w:name w:val="heading 2"/></w:style>
  <w:style w:type="paragraph" w:styleId="a"><w:name w:val="Normal"/></w:style>
  <w:style w:type="paragraph" w:styleId="4"><w:name w:val="标题 4"/></w:style>
</w:styles>"#;
        let map = parse_styles_heading_map(xml);
        assert_eq!(map.get("1"), Some(&1), "zh-CN 数字 styleId 经 name 判定");
        assert_eq!(map.get("2"), Some(&2));
        assert_eq!(map.get("4"), Some(&4), "中文样式名同样入表");
        assert!(!map.contains_key("a"), "Normal 不入表");
    }

    #[test]
    fn numeric_pstyle_resolved_via_styles_map() {
        // document.xml 用数字 styleId（zh-CN Word 风格），样式名在 styles.xml
        let styles = parse_styles_heading_map(
            r#"<w:styles xmlns:w="urn:x"><w:style w:styleId="2"><w:name w:val="heading 2"/></w:style></w:styles>"#,
        );
        let doc = r#"<w:document xmlns:w="urn:x"><w:body>
<w:p><w:pPr><w:pStyle w:val="2"/></w:pPr><w:r><w:t>数字样式标题</w:t></w:r></w:p>
<w:p><w:r><w:t>正文段落。</w:t></w:r></w:p>
</w:body></w:document>"#;
        let nodes = docx_raw_text(doc, &Numbering::default(), &styles).unwrap();
        let items: Vec<_> = nodes
            .into_iter()
            .filter_map(|n| match n {
                DocxNode::Item(i) => Some(i),
                _ => None,
            })
            .collect();
        assert_eq!(items[0].level, Some(2), "数字 styleId 经 styles 映射出层级");
        assert_eq!(items[1].level, None);
    }

    #[test]
    fn styles_map_corrupt_xml_yields_empty() {
        let map = parse_styles_heading_map("<w:styles 未闭合");
        assert!(map.is_empty());
    }

    #[test]
    fn styles_map_follows_based_on_and_outline_lvl_and_breaks_cycles() {
        let xml = r#"
<w:styles xmlns:w="urn:x">
  <w:style w:styleId="H2"><w:name w:val="heading 2"/></w:style>
  <w:style w:styleId="Mid"><w:name w:val="CustomMid"/><w:basedOn w:val="H2"/></w:style>
  <w:style w:styleId="Leaf"><w:name w:val="CustomLeaf"/><w:basedOn w:val="Mid"/></w:style>
  <w:style w:styleId="Reset"><w:name w:val="BodyLike"/><w:basedOn w:val="H2"/><w:pPr><w:outlineLvl w:val="9"/></w:pPr></w:style>
  <w:style w:styleId="ByOutline"><w:name w:val="SectionX"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
  <w:style w:styleId="DocTitle"><w:name w:val="Title"/></w:style>
  <w:style w:styleId="CycA"><w:basedOn w:val="CycB"/></w:style>
  <w:style w:styleId="CycB"><w:basedOn w:val="CycA"/></w:style>
</w:styles>"#;
        let map = parse_styles_heading_map(xml);
        assert_eq!(map.get("Leaf"), Some(&2), "两跳 basedOn 继承 heading 2");
        assert_eq!(map.get("Reset"), None, "outlineLvl=9 显式终止继承");
        assert_eq!(map.get("ByOutline"), Some(&3), "outlineLvl=2 对应 3 级标题");
        assert_eq!(map.get("DocTitle"), Some(&1), "Title 映射 1 级标题");
        assert_eq!(map.get("CycA"), None, "循环继承安全退出");
    }

    #[test]
    fn docx_omml_inline_and_display_convert_to_latex_preserving_writeback_flag() {
        let doc = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><w:body>
            <w:p><w:r><w:t>令 </w:t></w:r><m:oMath><m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f></m:oMath><w:r><w:t> 为真</w:t></w:r></w:p>
            <w:p><m:oMathPara><m:oMath><m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath></m:oMathPara></w:p>
        </w:body></w:document>"#;
        let (nodes, sidecar) =
            docx_raw_text_with_slots(doc, &Numbering::default(), &HashMap::new(), true).unwrap();
        let items: Vec<_> = nodes
            .into_iter()
            .filter_map(|n| match n {
                DocxNode::Item(i) => Some(i),
                _ => None,
            })
            .collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, r"令 $\frac{a}{b}$ 为真");
        assert_eq!(items[1].text, r"$$x^{2}$$");
        // 回写保真守卫：含公式段落置 has_non_text_inline 且 m:t 不污染 wt_spans
        match &sidecar.slots[0] {
            DocxSlot::Para(sp) => {
                assert!(sp.has_non_text_inline);
                assert_eq!(sp.wt_spans.len(), 2, "只记 w:t，不收 m:t");
            }
            _ => panic!("expected Para slot"),
        }
        match &sidecar.slots[1] {
            DocxSlot::Para(sp) => {
                assert!(sp.has_non_text_inline);
                assert!(sp.wt_spans.is_empty(), "纯公式段无 w:t 槽位");
            }
            _ => panic!("expected Para slot"),
        }
    }
}
