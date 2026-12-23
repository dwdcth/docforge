use super::*;

#[test]
fn test_sst_empty() {
    let sst = SharedStrings { items: vec![] };
    assert_eq!(sst.get(0), None);
}

#[test]
fn test_sst_parse() {
    let xml = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="2">
      <si><t>Hello</t></si>
      <si><t>World</t></si>
    </sst>"#;
    let items = parse_sst_items(xml).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0], "Hello");
    assert_eq!(items[1], "World");
}

/// 整行空白的记录不产出（对齐 Python `if any(c.strip() for c in cur)`）。
#[test]
fn test_sheet_skips_blank_rows() {
    let xml = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>甲</t></is></c><c r="B1" t="inlineStr"><is><t>乙</t></is></c></row>"#,
        r#"<row r="2"><c r="A2"/><c r="B2"/></row>"#,
        r#"<row r="3"><c r="A3" t="inlineStr"><is><t> </t></is></c></row>"#,
        r#"<row r="4"><c r="A4" t="inlineStr"><is><t>丙</t></is></c></row>"#,
        r#"</sheetData></worksheet>"#
    );
    let sst = SharedStrings { items: vec![] };
    let rows = parse_sheet_rows(xml, &sst, &Styles::default()).unwrap();
    let texts: Vec<Vec<String>> = rows.iter().map(ParsedRow::texts).collect();
    assert_eq!(
        texts,
        vec![
            vec!["甲".to_string(), "乙".to_string()],
            vec!["丙".to_string()],
        ]
    );
    // 行号不回收：第 2/3 行被跳过，第 4 行仍是 3（`A4` 的合并区才对得上）
    let numbers: Vec<usize> = rows.iter().map(|r| r.number).collect();
    assert_eq!(numbers, vec![0, 3]);
}

#[test]
fn test_sheet_names() {
    let xml = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
      xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
      <sheets>
        <sheet name="Sheet1" r:id="rId1"/>
        <sheet name="Sheet2" r:id="rId2"/>
      </sheets>
    </workbook>"#;
    let sheets = parse_sheet_names(xml).unwrap();
    assert_eq!(sheets.len(), 2);
    assert_eq!(sheets[0].1, "Sheet1");
}

/// reader 迁移 smoke：最小 xlsx（workbook + sharedStrings + sheet），走完整 ZIP → 事件流路径。
///
/// 覆盖 `local_name()` 元素匹配、`attr.value`（Cow<str>）取值与共享字符串实体解码。
#[test]
fn smoke_parse_minimal_xlsx_zip() {
    use std::io::Write;

    const WORKBOOK: &str = concat!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<sheets><sheet name="S1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    const SST: &str = concat!(
        r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<si><t>甲</t></si><si><t>乙 &amp; 丙</t></si></sst>"#
    );
    const SHEET: &str = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<sheetViews><sheetView workbookViewId="0">"#,
        r#"<pane ySplit="1" topLeftCell="A2" state="frozen"/>"#,
        r#"</sheetView></sheetViews><sheetData><row r="1">"#,
        r#"<c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c>"#,
        r#"</row></sheetData></worksheet>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_xlsx_smoke");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("min.xlsx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("xl/workbook.xml", WORKBOOK),
            ("xl/sharedStrings.xml", SST),
            ("xl/worksheets/sheet1.xml", SHEET),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }

    let raw = XlsxRawBackend::default()
        .parse(&path)
        .unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(raw.pages.len(), 1);
    assert_eq!(raw.pages[0].name.as_deref(), Some("S1"));
    assert_eq!(raw.pages[0].items.len(), 1);
    assert_eq!(raw.pages[0].items[0].text, "甲,乙 & 丙");
    // 冻结窗格必须穿透到 TableData（assemble 原样透传，Block.table.header_rows=1）
    let table = raw.pages[0].items[0].table.as_ref().expect("缺 table");
    assert_eq!(
        table.rows,
        vec![vec!["甲".to_string(), "乙 & 丙".to_string()]]
    );
    assert_eq!(table.header_rows, 1);
    // 元信息也必须穿透（Python 侧同样挂 merges/truncated，空表也要有键）
    assert_eq!(
        raw.pages[0].items[0].meta.get("merges"),
        Some(&crate::model::MetaValue::List(vec![]))
    );
    assert_eq!(
        raw.pages[0].items[0].meta.get("truncated"),
        Some(&crate::model::MetaValue::Bool(false))
    );
}

/// 冻结首行 → `header_rows = 1`（与 Python 判据一致）。
#[test]
fn frozen_pane_marks_header_row() {
    let xml = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<sheetViews><sheetView workbookViewId="0">"#,
        r#"<pane xSplit="0" ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/>"#,
        r#"</sheetView></sheetViews><sheetData/></worksheet>"#
    );
    assert_eq!(parse_sheet_meta(xml).header_rows, 1);
}

/// 未冻结 / 只冻列 / ySplit 非正 → 不算表头。
#[test]
fn unfrozen_pane_is_not_header() {
    let cases = [
        // 无 state（仅拆分窗格）
        r#"<worksheet><sheetViews><sheetView><pane ySplit="1"/></sheetView></sheetViews></worksheet>"#,
        // 只冻结列
        r#"<worksheet><sheetViews><sheetView><pane xSplit="2" ySplit="0" state="frozen"/></sheetView></sheetViews></worksheet>"#,
        // 坏属性值
        r#"<worksheet><sheetViews><sheetView><pane ySplit="abc" state="frozen"/></sheetView></sheetViews></worksheet>"#,
        // 完全没有 sheetViews
        r#"<worksheet><sheetData/></worksheet>"#,
    ];
    for xml in cases {
        assert_eq!(parse_sheet_meta(xml).header_rows, 0, "{xml}");
    }
}

/// `<mergeCell ref>` 按文档顺序收进 `merges`；缺 ref / 空 ref 忽略。
#[test]
fn merge_cells_collected_in_document_order() {
    let xml = concat!(
        r#"<worksheet><sheetData/><mergeCells count="3">"#,
        r#"<mergeCell ref="B1:C1"/><mergeCell ref="A2:A3"/>"#,
        r#"<mergeCell ref=""/><mergeCell/>"#,
        r#"</mergeCells></worksheet>"#
    );
    assert_eq!(
        parse_sheet_meta(xml).merges,
        vec!["B1:C1".to_string(), "A2:A3".to_string()]
    );
}

/// 没有 `mergeCells` → 空列表（不是 None：Python 侧写 `or []` 后同样是 `[]`）。
#[test]
fn no_merge_cells_yields_empty_list() {
    assert!(parse_sheet_meta(r#"<worksheet><sheetData/></worksheet>"#)
        .merges
        .is_empty());
}

/// `expand`：左上值铺满合并区，行按**列号**稠密对齐；
/// 空行不产出但行号不回收（`A2:A4` 仍命中第 4 行）。
#[test]
fn expand_fills_merge_area_and_aligns_columns() {
    let xml = concat!(
        r#"<worksheet><sheetData>"#,
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>地区</t></is></c>"#,
        r#"<c r="B1" t="inlineStr"><is><t>销量</t></is></c></row>"#,
        r#"<row r="2"><c r="A2" t="inlineStr"><is><t>华东</t></is></c>"#,
        r#"<c r="B2" t="inlineStr"><is><t>10</t></is></c></row>"#,
        r#"<row r="3"/>"#,
        r#"<row r="4"><c r="B4" t="inlineStr"><is><t>20</t></is></c></row>"#,
        r#"</sheetData><mergeCells count="1"><mergeCell ref="A2:A4"/></mergeCells></worksheet>"#
    );
    let sst = SharedStrings { items: vec![] };
    let styles = Styles::default();
    let parsed = parse_sheet_rows(xml, &sst, &styles).unwrap();
    let meta = parse_sheet_meta(xml);
    // 默认 `mark`：行保持紧凑（历史行为），`A4` 没有值就是没有
    let compact: Vec<Vec<String>> = parsed.iter().map(ParsedRow::texts).collect();
    assert_eq!(
        compact,
        vec![
            vec!["地区".to_string(), "销量".to_string()],
            vec!["华东".to_string(), "10".to_string()],
            vec!["20".to_string()],
        ]
    );
    // `expand`：第 4 行补上 A 列的「华东」，且与 B 列对齐（不是挤到索引 0）
    assert_eq!(
        expand_merges(&parsed, &meta.merges),
        vec![
            vec!["地区".to_string(), "销量".to_string()],
            vec!["华东".to_string(), "10".to_string()],
            vec!["华东".to_string(), "20".to_string()],
        ]
    );
}

/// 省略 `r` 属性（`<row>` / `<c>` 都没有 `r`）时列号按出现顺序定。
///
/// 曾经一律当 0 列：紧凑输出（`texts` 靠稳定排序）看不出问题，但 `expand`
/// 按列号定位时同行单元格会互相覆盖——`xlsx_rich.xlsx` 这类手造 fixture
/// 就是把「姓名/张三」压成一个值的（0.2.0 发布后实测发现）。
#[test]
fn expand_handles_cells_without_ref() {
    let xml = concat!(
        r#"<worksheet><sheetData>"#,
        r#"<row><c t="inlineStr"><is><t>姓名</t></is></c>"#,
        r#"<c t="inlineStr"><is><t>张三</t></is></c></row>"#,
        r#"<row><c t="inlineStr"><is><t>李四</t></is></c>"#,
        r#"<c t="inlineStr"><is><t>100</t></is></c></row>"#,
        r#"</sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#
    );
    let sst = SharedStrings { items: vec![] };
    let styles = Styles::default();
    let parsed = parse_sheet_rows(xml, &sst, &styles).unwrap();
    let meta = parse_sheet_meta(xml);
    // 列号：0、1（不是 0、0）
    assert_eq!(
        parsed[0].cells,
        vec![(0, "姓名".to_string()), (1, "张三".to_string())]
    );
    assert_eq!(
        parsed[1].cells,
        vec![(0, "李四".to_string()), (1, "100".to_string())]
    );
    // mark：紧凑输出不变（历史行为与 Python 一致）
    let compact: Vec<Vec<String>> = parsed.iter().map(ParsedRow::texts).collect();
    assert_eq!(
        compact,
        vec![
            vec!["姓名".to_string(), "张三".to_string()],
            vec!["李四".to_string(), "100".to_string()],
        ]
    );
    // expand：A1:B1 已铺满，两行都保持两列——修复前同一行的值会因列号全 0
    // 互相覆盖（第 2 行只剩 ["100"]）
    assert_eq!(expand_merges(&parsed, &meta.merges), compact);
}

/// 三态穿透到 `RawPage`：`mark` 标注、`ignore` 清空标注、`expand` 填值，行数据只在
/// `expand` 时变。默认（不带选项）必须与历史输出一致。
#[test]
fn merge_cell_policy_three_states() {
    use std::io::Write;

    const WORKBOOK: &str = concat!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<sheets><sheet name="S1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    const WB_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
        r#"</Relationships>"#
    );
    const SHEET: &str = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>地区</t></is></c>"#,
        r#"<c r="B1" t="inlineStr"><is><t>销量</t></is></c></row>"#,
        r#"<row r="2"><c r="A2" t="inlineStr"><is><t>华东</t></is></c>"#,
        r#"<c r="B2" t="inlineStr"><is><t>10</t></is></c></row>"#,
        r#"<row r="3"><c r="B3" t="inlineStr"><is><t>20</t></is></c></row>"#,
        r#"</sheetData><mergeCells count="1"><mergeCell ref="A2:A3"/></mergeCells></worksheet>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_xlsx_merge_policy");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("merge.xlsx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("xl/workbook.xml", WORKBOOK),
            ("xl/_rels/workbook.xml.rels", WB_RELS),
            ("xl/worksheets/sheet1.xml", SHEET),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }
    let path = path.clone();

    let rows_of = |raw: &crate::plugin::RawDoc| -> Vec<Vec<String>> {
        raw.pages[0].items[0]
            .table
            .as_ref()
            .expect("缺 table")
            .rows
            .clone()
    };
    let merges_of = |raw: &crate::plugin::RawDoc| -> crate::model::MetaValue {
        raw.pages[0].items[0]
            .meta
            .get("merges")
            .cloned()
            .expect("缺 merges 元信息")
    };
    let marked = crate::model::MetaValue::List(vec!["A2:A3".to_string()]);

    // 默认（不带选项）= mark：只标注，行不动
    let default_raw = XlsxRawBackend::default().parse(&path).unwrap();
    assert_eq!(
        rows_of(&default_raw),
        vec![
            vec!["地区".to_string(), "销量".to_string()],
            vec!["华东".to_string(), "10".to_string()],
            vec!["20".to_string()],
        ]
    );
    assert_eq!(merges_of(&default_raw), marked);

    // mark 显式指定 → 同上
    let mark_raw = XlsxRawBackend::default()
        .with_merge_cell_policy(MergeCellPolicy::Mark)
        .parse(&path)
        .unwrap();
    assert_eq!(rows_of(&mark_raw), rows_of(&default_raw));

    // ignore：标注清空（仍是列表，与 Python `or []` 同形），行不动
    let ignore_raw = XlsxRawBackend::default()
        .with_merge_cell_policy(MergeCellPolicy::Ignore)
        .parse(&path)
        .unwrap();
    assert_eq!(
        merges_of(&ignore_raw),
        crate::model::MetaValue::List(vec![])
    );
    assert_eq!(rows_of(&ignore_raw), rows_of(&default_raw));

    // expand：第 3 行补上 A 列，标注保留（下游仍知道这块是合并来的）
    let expand_raw = XlsxRawBackend::default()
        .with_merge_cell_policy(MergeCellPolicy::Expand)
        .parse(&path)
        .unwrap();
    assert_eq!(
        rows_of(&expand_raw),
        vec![
            vec!["地区".to_string(), "销量".to_string()],
            vec!["华东".to_string(), "10".to_string()],
            vec!["华东".to_string(), "20".to_string()],
        ]
    );
    assert_eq!(merges_of(&expand_raw), marked);

    std::fs::remove_file(&path).ok();
}

#[test]
fn test_col_ref() {
    fn col(r: &str) -> usize {
        let letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        let mut col = 0usize;
        for c in letters.chars() {
            col = col * 26 + (c.to_ascii_uppercase() as u8 - b'A' + 1) as usize;
        }
        if col > 0 {
            col - 1
        } else {
            0
        }
    }
    assert_eq!(col("A1"), 0);
    assert_eq!(col("Z1"), 25);
    assert_eq!(col("AA1"), 26);
    assert_eq!(col("AB1"), 27);
}

/// legacy 批注：多 run 拼接、空白批注与缺 ref 的条目丢弃（与 Python 同口径）。
#[test]
fn legacy_comments_join_runs_and_skip_blank() {
    let xml = concat!(
        r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<authors><author>评审</author></authors><commentList>"#,
        r#"<comment ref="A2" authorId="0"><text><r><t>批注一</t></r><r><t>，第二段</t></r></text></comment>"#,
        r#"<comment ref="B3" authorId="0"><text><r><t> </t></r></text></comment>"#,
        r#"<comment ref="" authorId="0"><text><r><t>无引用</t></r></text></comment>"#,
        r#"<comment ref="C4" authorId="0"><text></text></comment>"#,
        r#"</commentList></comments>"#
    );
    let got = legacy_comment_texts(xml).unwrap();
    let got: Vec<(&str, &str)> = got
        .iter()
        .map(|c| (c.cell.as_str(), c.text.as_str()))
        .collect();
    assert_eq!(got, [("A2", "批注一，第二段")]);
}

/// threaded 批注：文本取 `<text>` 内字符数据并 trim。
#[test]
fn threaded_comments_take_text_element() {
    let xml = concat!(
        r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments">"#,
        r#"<threadedComment ref="A1" id="{c1}"><text> 线程批注 </text></threadedComment>"#,
        r#"<threadedComment ref="B2" id="{c2}"><text/></threadedComment>"#,
        r#"</ThreadedComments>"#
    );
    let got = threaded_comment_texts(xml).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].cell, "A1");
    assert_eq!(got[0].text, "线程批注");
}

/// 批注端到端：只在 opt-in 时读；threaded 优先于 legacy 镜像（不重复计数）。
#[test]
fn comments_read_only_when_opted_in() {
    use std::io::Write;

    const WORKBOOK: &str = concat!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<sheets><sheet name="S1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    const WB_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
        r#"</Relationships>"#
    );
    const SHEET: &str = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<sheetData><row><c t="inlineStr"><is><t>甲</t></is></c></row></sheetData></worksheet>"#
    );
    // sheet 级 rels：threaded 与 legacy 同时存在，target 用 `../` 相对路径
    const SHEET_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/>"#,
        r#"<Relationship Id="rId1" Type="http://schemas.microsoft.com/office/2017/10/relationships/threadedComment" Target="../threadedComments/threadedComment1.xml"/>"#,
        r#"</Relationships>"#
    );
    const LEGACY: &str = concat!(
        r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<commentList><comment ref="A1"><text><r><t>镜像文本</t></r></text></comment></commentList></comments>"#
    );
    const THREADED: &str = concat!(
        r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments">"#,
        r#"<threadedComment ref="A1"><text>线程批注</text></threadedComment></ThreadedComments>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_xlsx_comments");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("comments.xlsx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("xl/workbook.xml", WORKBOOK),
            ("xl/_rels/workbook.xml.rels", WB_RELS),
            ("xl/worksheets/sheet1.xml", SHEET),
            ("xl/worksheets/_rels/sheet1.xml.rels", SHEET_RELS),
            ("xl/comments1.xml", LEGACY),
            ("xl/threadedComments/threadedComment1.xml", THREADED),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }

    let p = &path;
    let on = XlsxRawBackend::new(true).parse(p).unwrap();
    let off = XlsxRawBackend::default().parse(p).unwrap();
    std::fs::remove_file(&path).ok();

    assert!(off.pages[0].comments.is_empty(), "默认不该读批注");
    let got: Vec<(&str, &str)> = on.pages[0]
        .comments
        .iter()
        .map(|c| (c.cell.as_str(), c.text.as_str()))
        .collect();
    assert_eq!(
        got,
        [("A1", "线程批注")],
        "threaded 优先，legacy 不被重复计入"
    );
    // 批注不进 items（页文本口径不受开关影响）
    assert_eq!(on.pages[0].items.len(), 1);
    assert_eq!(on.pages[0].items[0].text, "甲");
}

/// 两 sheet 的最小工作簿（S1: ab/cd/ef，S2: zz），供预算 / 上限用例复用。
fn two_sheet_workbook(dir: &str, file: &str) -> std::path::PathBuf {
    use std::io::Write;

    const WORKBOOK: &str = concat!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<sheets><sheet name="S1" sheetId="1" r:id="rId1"/>"#,
        r#"<sheet name="S2" sheetId="2" r:id="rId2"/></sheets></workbook>"#
    );
    const WB_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>"#,
        r#"</Relationships>"#
    );
    fn sheet(rows: &[&str]) -> String {
        let body: String = rows
            .iter()
            .enumerate()
            .map(|(i, v)| {
                format!(
                    r#"<row r="{}"><c r="A{}" t="inlineStr"><is><t>{v}</t></is></c></row>"#,
                    i + 1,
                    i + 1
                )
            })
            .collect();
        format!(
            concat!(
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
                "<sheetData>{body}</sheetData></worksheet>"
            ),
            body = body
        )
    }

    let dir = std::env::temp_dir().join(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(file);
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("xl/workbook.xml", WORKBOOK.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/worksheets/sheet1.xml", sheet(&["ab", "cd", "ef"])),
            ("xl/worksheets/sheet2.xml", sheet(&["zz"])),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }
    path
}

/// N 个 sheet 的最小工作簿，第 i 个 sheet 只有一行 `s{i}`。
///
/// 专门用来验证「部件级并行」的**保序**：并行只在 >1 个 sheet 且不开预算时生效，
/// 若切块拼接把顺序搞乱，页名与内容会一起错位。
fn multi_sheet_workbook(dir: &str, file: &str, n: usize) -> std::path::PathBuf {
    use std::io::Write;

    let sheets: String = (1..=n)
        .map(|i| format!(r#"<sheet name="S{i}" sheetId="{i}" r:id="rId{i}"/>"#))
        .collect();
    let workbook = format!(
        concat!(
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
            r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            "<sheets>{sheets}</sheets></workbook>"
        ),
        sheets = sheets
    );
    let rels: String = (1..=n)
        .map(|i| {
            format!(
                concat!(
                    r#"<Relationship Id="rId{i}" "#,
                    r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" "#,
                    r#"Target="worksheets/sheet{i}.xml"/>"#
                ),
                i = i
            )
        })
        .collect();
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
    );

    let dir = std::env::temp_dir().join(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(file);
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(workbook.as_bytes()).unwrap();
        zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        zw.write_all(rels.as_bytes()).unwrap();
        for i in 1..=n {
            zw.start_file(format!("xl/worksheets/sheet{i}.xml"), opts)
                .unwrap();
            let body = format!(
                concat!(
                    r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
                    r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>s{i}</t></is></c></row>"#,
                    "</sheetData></worksheet>"
                ),
                i = i
            );
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }
    path
}

/// 多 sheet 并行后仍按文档序出页（页名 = workbook 顺序，内容与该 sheet 对应）。
#[test]
fn parallel_sheets_keep_workbook_order() {
    let path = multi_sheet_workbook("docparser_office_xlsx_parallel_order", "order.xlsx", 5);
    let p = path.clone();
    let doc = XlsxRawBackend::default().parse(&p).unwrap();
    std::fs::remove_file(&path).ok();

    let names: Vec<_> = doc.pages.iter().map(|p| p.name.clone().unwrap()).collect();
    assert_eq!(
        names,
        vec!["S1", "S2", "S3", "S4", "S5"],
        "并行切块必须保序"
    );
    for (i, page) in doc.pages.iter().enumerate() {
        let rows = page.items[0].table.as_ref().unwrap().rows.clone();
        assert_eq!(
            rows,
            vec![vec![format!("s{}", i + 1)]],
            "第 {} 页内容串了",
            i + 1
        );
    }
}

/// 最小工作簿：`sheets` 为 `<sheets>` 整段；`sheet_xml=None` 则连 sheet1.xml 一起省。
fn minimal_xlsx(
    dir: &str,
    file: &str,
    sheets: &str,
    sheet_xml: Option<&str>,
) -> std::path::PathBuf {
    use std::io::Write;

    let workbook = format!(
        concat!(
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
            r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
            "{sheets}</workbook>"
        ),
        sheets = sheets
    );
    let mut parts: Vec<(&str, String)> = vec![("xl/workbook.xml", workbook)];
    if let Some(body) = sheet_xml {
        parts.push((
            "xl/_rels/workbook.xml.rels",
            concat!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
                r#"</Relationships>"#
            )
            .to_string(),
        ));
        parts.push(("xl/worksheets/sheet1.xml", body.to_string()));
    }

    let dir = std::env::temp_dir().join(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(file);
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in parts {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    }
    path
}

/// 零 sheet 的 workbook 是坏包：必须 `corrupt`，不能静默返回 0 页
/// （对齐 Python `if not pages: corrupt("未解析到任何 sheet")`）。
#[test]
fn zero_sheet_workbook_is_corrupt() {
    let path = minimal_xlsx("docparser_office_xlsx_zero", "zero.xlsx", "<sheets/>", None);
    let err = XlsxRawBackend::default()
        .parse(&path)
        .unwrap_err();
    assert_eq!(
        err.code,
        crate::error::ErrorCode::Corrupt,
        "{}",
        err.message
    );
}

/// 有 sheet 但没数据 = 合法文档（1 页 0 项），不能被「零内容一律报错」误伤。
#[test]
fn empty_data_sheet_is_not_corrupt() {
    let path = minimal_xlsx(
        "docparser_office_xlsx_empty_sheet",
        "empty.xlsx",
        r#"<sheets><sheet name="空表" sheetId="1" r:id="rId1"/></sheets>"#,
        Some(concat!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<sheetData/></worksheet>"#
        )),
    );
    let doc = XlsxRawBackend::default()
        .parse(&path)
        .unwrap();
    assert_eq!(doc.pages.len(), 1);
    assert_eq!(doc.pages[0].name.as_deref(), Some("空表"));
    let joined: String = doc.pages[0].items.iter().map(|i| i.text.as_str()).collect();
    assert!(joined.is_empty(), "空表不该产出文本：{joined:?}");
}

/// 截断预算：按行累计字符数（行内 `,` + 行尾 `\n` 都算），整行放不下就丢该行，
/// 命中后其余 sheet 不再解析、页级 `truncated` 置真（对齐 Python `_budget`）。
#[test]
fn truncate_drops_rows_and_later_sheets() {
    let path = two_sheet_workbook("docparser_office_xlsx_truncate", "truncate.xlsx");
    let p = path.clone();

    // 每行开销 = 2 字符 + 0 分隔符 + 1 换行 = 3；预算 5 → 只放得下第 1 行
    let on = XlsxRawBackend::default()
        .with_truncate(1, 5)
        .parse(&p)
        .unwrap();
    // threshold 命中但 size = 0 → 关闭（对齐 Python：任一为 0 即不启用）
    let off = XlsxRawBackend::default()
        .with_truncate(1, 0)
        .parse(&p)
        .unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(on.pages.len(), 1, "命中预算后不再解析后续 sheet");
    let rows = on.pages[0].items[0].table.as_ref().unwrap().rows.clone();
    assert_eq!(rows, vec![vec!["ab".to_string()]]);
    assert_eq!(
        on.pages[0].items[0].meta.get("truncated"),
        Some(&crate::model::MetaValue::Bool(true))
    );
    assert_eq!(off.pages.len(), 2, "size = 0 时预算关闭");
    assert_eq!(
        off.pages[0].items[0].table.as_ref().unwrap().rows.len(),
        3,
        "预算关闭时保留全部行"
    );
}

/// sheet 上限：超出直接丢弃且**不**置 `truncated`（Python `sheets[:max_sheets]`），
/// 且保留的是文档序前 N 个 sheet（页名不变）。
#[test]
fn max_sheets_drops_extra_sheets_without_flag() {
    let path = two_sheet_workbook("docparser_office_xlsx_max_sheets", "max.xlsx");
    let p = path.clone();
    let doc = XlsxRawBackend::default()
        .with_max_sheets(1)
        .parse(&p)
        .unwrap();
    let all = XlsxRawBackend::default().parse(&p).unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(doc.pages.len(), 1, "只留前 1 个 sheet");
    assert_eq!(doc.pages[0].name.as_deref(), Some("S1"), "保留文档序首个");
    assert_eq!(
        doc.pages[0].items[0].meta.get("truncated"),
        Some(&crate::model::MetaValue::Bool(false)),
        "sheet 上限不是预算截断，不置 truncated"
    );
    assert_eq!(doc.pages[0].items[0].table.as_ref().unwrap().rows.len(), 3);
    assert_eq!(all.pages.len(), 2, "0 = 不限");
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

/// sheet 内嵌图（`ocr_images`）：`sheet → drawing → media`，只进 `Page.images`。
///
/// 与 docx/pptx 的区别是**不去重**：Python 对每张 drawing 的每个 blip 各产一项，
/// 同一 media 被两个 drawing 引用就出两条；去重只发生在单个 drawing 内部
/// （`_blip_rids` 的 rid 去重）。过小图照样被 `_MIN_IMG_PX` 滤掉。
#[test]
fn sheet_images_read_only_when_opted_in() {
    use std::io::Write;

    const WORKBOOK: &str = concat!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<sheets><sheet name="S1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );
    const WB_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
        r#"</Relationships>"#
    );
    const SHEET: &str = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<sheetData><row><c t="inlineStr"><is><t>甲</t></is></c></row></sheetData></worksheet>"#
    );
    const SHEET_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/>"#,
        r#"<Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing2.xml"/>"#,
        r#"</Relationships>"#
    );
    // drawing1：同一 blip 重复两次（drawing 内去重）+ 过小图（过滤）
    const DRAWING1: &str = concat!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" "#,
        r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<a:blip r:embed="rId1"/><a:blip r:embed="rId1"/><a:blip r:embed="rId3"/></xdr:wsDr>"#
    );
    // drawing2：引用同一张图 → 跨 drawing 不去重，再出一项
    const DRAWING2: &str = concat!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" "#,
        r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<a:blip r:embed="rId1"/></xdr:wsDr>"#
    );
    const DRAWING_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/pic1.png"/>"#,
        r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/tiny.png"/>"#,
        r#"</Relationships>"#
    );

    let dir = std::env::temp_dir().join("docparser_office_xlsx_images");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("images.xlsx");
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("xl/workbook.xml", WORKBOOK),
            ("xl/_rels/workbook.xml.rels", WB_RELS),
            ("xl/worksheets/sheet1.xml", SHEET),
            ("xl/worksheets/_rels/sheet1.xml.rels", SHEET_RELS),
            ("xl/drawings/drawing1.xml", DRAWING1),
            ("xl/drawings/drawing2.xml", DRAWING2),
            ("xl/drawings/_rels/drawing1.xml.rels", DRAWING_RELS),
            ("xl/drawings/_rels/drawing2.xml.rels", DRAWING_RELS),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body.as_bytes()).unwrap();
        }
        zw.start_file("xl/media/pic1.png", opts).unwrap();
        zw.write_all(&png_bytes(120, 80)).unwrap();
        zw.start_file("xl/media/tiny.png", opts).unwrap();
        zw.write_all(&png_bytes(20, 20)).unwrap();
        zw.finish().unwrap();
    }

    let p = &path;
    let on = XlsxRawBackend::default()
        .with_ocr_images(true)
        .parse(p)
        .unwrap();
    let off = XlsxRawBackend::default().parse(p).unwrap();
    std::fs::remove_file(&path).ok();

    assert!(off.pages[0].images.is_empty(), "默认不该读图");
    let imgs = &on.pages[0].images;
    assert_eq!(imgs.len(), 2, "drawing1 一项 + drawing2 一项");
    for im in imgs {
        assert_eq!(im.ext, "png");
        assert_eq!(im.px, Some((120, 80)));
        assert_eq!(im.data, png_bytes(120, 80));
    }
    // 图片不进 items（sheet 文本口径不受开关影响）
    assert_eq!(on.pages[0].items.len(), 1);
    assert_eq!(on.pages[0].items[0].text, "甲");
}
