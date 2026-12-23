use super::*;
use crate::backends::office::open_zip;
use crate::plugin::ParseCapability as _;
use std::io::Write as _;
use std::path::PathBuf;

use crate::emit::to_translation_units;
use crate::model::BlockKind;

const MAIN_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// 单 sheet（S1）工作簿骨架。
const WB_XML: &str = concat!(
    r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
    r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
    r#"<sheets><sheet name="S1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
);
const WB_RELS: &str = concat!(
    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
    r#"</Relationships>"#
);
/// xf0 = General、xf1 = 内置日期格式 14（`s="1"` 的日期格引用）。
const STYLES_XML: &str = concat!(
    r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
    r#"<cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#
);
const SST_XML: &str = concat!(
    r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
    r#"<si><t>名称</t></si><si><t>数量</t></si></sst>"#
);
const CT_XML: &str = concat!(
    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
    r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
    r#"<Default Extension="xml" ContentType="application/xml"/>"#,
    r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
    r#"</Types>"#
);

fn worksheet(rows: &str, extra: &str) -> String {
    format!(
        r#"<worksheet xmlns="{MAIN_NS}"><sheetData>{rows}</sheetData>{extra}</worksheet>"#
    )
}

fn case_dir(case: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "docforge_writeback_xlsx_{}_{}",
        std::process::id(),
        case
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_xlsx(path: &Path, parts: &[(&str, String)]) {
    let f = std::fs::File::create(path).unwrap();
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in parts {
        zw.start_file(*name, opts).unwrap();
        zw.write_all(body.as_bytes()).unwrap();
    }
    zw.finish().unwrap();
}

/// 与 writeback 同一套装配（= 提取侧默认装配）。
fn parse_doc(path: &Path) -> crate::model::Document {
    let raw = XlsxRawBackend::default().parse(path).unwrap();
    OfficePlugin::default().assemble(&raw)
}

fn table_rows(path: &Path, page: usize) -> Vec<Vec<String>> {
    parse_doc(path).pages[page].blocks[0]
        .table
        .as_ref()
        .unwrap()
        .rows
        .clone()
}

/// (id, 译文) 二元组回写（`From<(String, String)>` = 无源校验形态），
/// 返回报告（多数用例不断言报告，忽略返回值即可）。
fn write(
    in_path: &Path,
    out_path: &Path,
    tr: &[(&str, &str)],
    strategy: BiStrategy,
) -> crate::writeback::WritebackReport {
    let pairs: Vec<crate::emit::TranslationPair> =
        tr.iter().map(|(a, b)| (a.to_string(), b.to_string()).into()).collect();
    writeback_xlsx(in_path, &pairs, strategy, out_path).unwrap()
}

/// (id, ①源文本, 译文) 三元组回写（`From<(String, String, String)>` =
/// 带源校验形态），返回报告。
fn write_src(
    in_path: &Path,
    out_path: &Path,
    tr: &[(&str, &str, &str)],
    strategy: BiStrategy,
) -> crate::writeback::WritebackReport {
    let pairs: Vec<crate::emit::TranslationPair> = tr
        .iter()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()).into())
        .collect();
    writeback_xlsx(in_path, &pairs, strategy, out_path).unwrap()
}

fn entry_bytes(zip_path: &Path, name: &str) -> Vec<u8> {
    let mut z = open_zip(zip_path).unwrap();
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut z.by_name(name).unwrap(), &mut buf).unwrap();
    buf
}

fn entry_str(zip_path: &Path, name: &str) -> String {
    String::from_utf8(entry_bytes(zip_path, name)).unwrap()
}

/// 金测（核心验收）：TranslationOnly 往返 —— 共享串 / 内联串格全译替换，
/// 数字格与日期格被「可写判据 + 文本守卫」双重拦下原样不动，且
/// sharedStrings.xml 字节不变（inlineStr 化：改写局部于 `<c>`）。
#[test]
fn translation_only_roundtrip_guards_numbers_and_shared_strings() {
    let dir = case_dir("tonly");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        concat!(
            r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>"#,
            r#"<row r="2"><c r="A2" t="inlineStr"><is><t>华东</t></is></c><c r="B2" t="n"><v>220</v></c></row>"#,
            r#"<row r="3"><c r="A3" s="1" t="n"><v>45292</v></c><c r="B3" t="inlineStr"><is><t>备注</t></is></c></row>"#,
        ),
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("[Content_Types].xml", CT_XML.to_string()),
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/sharedStrings.xml", SST_XML.to_string()),
            ("xl/styles.xml", STYLES_XML.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    // 单元流：格阈值恒 1，数字/日期格也产单元（解析侧有格式化文本）
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        [
            "pS1-b0-r0c0",
            "pS1-b0-r0c1",
            "pS1-b0-r1c0",
            "pS1-b0-r1c1",
            "pS1-b0-r2c0",
            "pS1-b0-r2c1",
        ]
    );
    // 文本口径：共享串解引用、内联串、数字规整、日期格式化各就各位
    assert_eq!(units[0].text, "名称");
    assert_eq!(units[1].text, "数量");
    assert_eq!(units[2].text, "华东");
    assert_eq!(units[3].text, "220");
    let date_text = units[4].text.clone();
    assert!(date_text.contains("24"), "日期格按解析侧格式化：{date_text}");
    assert_eq!(units[5].text, "备注");

    // 格单元全译（含数字/日期格——回写侧应守卫跳过这两类）
    let translated: Vec<crate::emit::TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("[{}]", u.text)).into())
        .collect();
    let out_path = dir.join("out.xlsx");
    writeback_xlsx(&in_path, &translated, BiStrategy::TranslationOnly, &out_path).unwrap();

    // 重解析：命中字符格 == 译文；数字/日期格原样
    let got = table_rows(&out_path, 0);
    assert_eq!(
        got,
        vec![
            vec!["[名称]".to_string(), "[数量]".to_string()],
            vec!["[华东]".to_string(), "220".to_string()],
            vec![date_text, "[备注]".to_string()],
        ]
    );

    // sharedStrings.xml 字节不变（inlineStr 化断言）+ 数字/日期格 XML 原样
    assert_eq!(
        entry_bytes(&in_path, "xl/sharedStrings.xml"),
        entry_bytes(&out_path, "xl/sharedStrings.xml")
    );
    let out_sheet = entry_str(&out_path, "xl/worksheets/sheet1.xml");
    assert!(out_sheet.contains(r#"<c r="B2" t="n"><v>220</v></c>"#), "{out_sheet}");
    assert!(out_sheet.contains(r#"<c r="A3" s="1" t="n"><v>45292</v></c>"#));
    assert!(out_sheet.contains(r#"<c r="A1" t="inlineStr"><is><t>[名称]</t></is></c>"#));
    // 样式属性保留（s="1" 跟着译文走）
    assert!(out_sheet.contains(r#"t="inlineStr"><is><t>[备注]</t></is></c>"#));
    // 未触及部件字节透传
    assert_eq!(entry_bytes(&in_path, "xl/styles.xml"), entry_bytes(&out_path, "xl/styles.xml"));
    assert_eq!(
        entry_bytes(&in_path, "[Content_Types].xml"),
        entry_bytes(&out_path, "[Content_Types].xml")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// ref 换算：AA 列及以后 + used-range 非自 A1 起（跳行）+ 缺 `r` 引用的格
/// （列 = 上一格 +1、行 = 行序号 +1 换算出引用落名）。
#[test]
fn ref_conversion_beyond_z_and_offset_used_range() {
    let dir = case_dir("ref");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        concat!(
            r#"<row r="2"><c r="Z2" t="inlineStr"><is><t>廿六</t></is></c><c r="AA2" t="inlineStr"><is><t>廿七</t></is></c></row>"#,
            r#"<row r="4"/>"#,
            r#"<row r="5"><c r="C5" t="inlineStr"><is><t>深处</t></is></c></row>"#,
            r#"<row r="6"><c t="inlineStr"><is><t>无引用</t></is></c><c t="inlineStr"><is><t>次列</t></is></c></row>"#,
        ),
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    // 空行 r=4 不占行位：深处 = r1；缺引用格补列：无引用 = r2c0、次列 = r2c1
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        ["pS1-b0-r0c0", "pS1-b0-r0c1", "pS1-b0-r1c0", "pS1-b0-r2c0", "pS1-b0-r2c1"]
    );
    let translated: Vec<crate::emit::TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("[{}]", u.text)).into())
        .collect();
    let out_path = dir.join("out.xlsx");
    writeback_xlsx(&in_path, &translated, BiStrategy::TranslationOnly, &out_path).unwrap();

    // 多字母列与偏移行的原引用原样落位；缺引用格按换算 ref 补名
    let out_sheet = entry_str(&out_path, "xl/worksheets/sheet1.xml");
    assert!(out_sheet.contains(r#"<c r="Z2" t="inlineStr"><is><t>[廿六]</t></is></c>"#), "{out_sheet}");
    assert!(out_sheet.contains(r#"<c r="AA2" t="inlineStr"><is><t>[廿七]</t></is></c>"#));
    assert!(out_sheet.contains(r#"<c r="C5" t="inlineStr"><is><t>[深处]</t></is></c>"#));
    assert!(out_sheet.contains(r#"<c r="A6" t="inlineStr"><is><t>[无引用]</t></is></c>"#));
    assert!(out_sheet.contains(r#"<c r="B6" t="inlineStr"><is><t>[次列]</t></is></c>"#));

    // 重解析：网格与译文都对
    assert_eq!(
        table_rows(&out_path, 0),
        vec![
            vec!["[廿六]".to_string(), "[廿七]".to_string()],
            vec!["[深处]".to_string()],
            vec!["[无引用]".to_string(), "[次列]".to_string()],
        ]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// BilingualInline：格内 `原文\n译文`（同 inlineStr 写回，换行进 `<t>`）。
#[test]
fn bilingual_inline_joins_translation_in_cell() {
    let dir = case_dir("inline");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>甲</t></is></c><c r="B1" t="inlineStr"><is><t>乙</t></is></c></row>"#,
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    let out_path = dir.join("out.xlsx");
    write(
        &in_path,
        &out_path,
        &[("pS1-b0-r0c0", "Alpha"), ("pS1-b0-r0c1", "Beta")],
        BiStrategy::BilingualInline,
    );

    // 格文本 = 原文\n译文（提取侧格内换行同口径）；XML 层是单 `<t>` 带换行
    assert_eq!(
        table_rows(&out_path, 0),
        vec![vec![
            "甲\nAlpha".to_string(),
            "乙\nBeta".to_string(),
        ]]
    );
    let out_sheet = entry_str(&out_path, "xl/worksheets/sheet1.xml");
    assert!(out_sheet.contains("<is><t>甲\nAlpha</t></is>"), "{out_sheet}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// OriginalPlusAppendix：正文格原样，追加「译文」sheet（表头 + 单元格 ref /
/// 原文 / 译文），workbook 声明 / rels / content-types 三处接线，可重解析。
#[test]
fn appendix_appends_translated_sheet() {
    let dir = case_dir("appendix");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        concat!(
            r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>"#,
            r#"<row r="2"><c r="A2" t="inlineStr"><is><t>华东</t></is></c><c r="B2" t="n"><v>220</v></c></row>"#,
            r#"<row r="3"><c r="A3" s="1" t="n"><v>45292</v></c><c r="B3" t="inlineStr"><is><t>备注</t></is></c></row>"#,
        ),
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("[Content_Types].xml", CT_XML.to_string()),
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/sharedStrings.xml", SST_XML.to_string()),
            ("xl/styles.xml", STYLES_XML.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    let units = to_translation_units(&parse_doc(&in_path));
    let translated: Vec<crate::emit::TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("[{}]", u.text)).into())
        .collect();
    let out_path = dir.join("out.xlsx");
    writeback_xlsx(&in_path, &translated, BiStrategy::OriginalPlusAppendix, &out_path).unwrap();

    // 正文 sheet 原样；附录 sheet 可重解析
    assert_eq!(parse_doc(&out_path).pages.len(), 2);
    assert_eq!(parse_doc(&out_path).pages[0].name.as_deref(), Some("S1"));
    let orig_rows = table_rows(&in_path, 0);
    assert_eq!(table_rows(&out_path, 0), orig_rows, "正文格一律不动");

    let appendix = parse_doc(&out_path).pages[1].clone();
    assert_eq!(appendix.name.as_deref(), Some("译文"));
    let rows: Vec<Vec<String>> = appendix.blocks[0]
        .table
        .as_ref()
        .unwrap()
        .rows
        .clone();
    assert_eq!(rows[0], vec!["单元格".to_string(), "原文".to_string(), "译文".to_string()]);
    // S1 形如单元格引用 → 引用带单引号；数字格（220）不进附录（不可写）
    assert_eq!(rows[1], vec!["'S1'!A1".to_string(), "名称".to_string(), "[名称]".to_string()]);
    assert_eq!(rows[2], vec!["'S1'!B1".to_string(), "数量".to_string(), "[数量]".to_string()]);
    assert_eq!(rows[3], vec!["'S1'!A2".to_string(), "华东".to_string(), "[华东]".to_string()]);
    assert_eq!(rows[4], vec!["'S1'!B3".to_string(), "备注".to_string(), "[备注]".to_string()]);
    assert_eq!(rows.len(), 5, "表头 + 4 条可写格（数字/日期格不进附录）");

    // workbook 声明 / rels 关系 / content-types override 三处接线
    let out_wb = entry_str(&out_path, "xl/workbook.xml");
    assert!(out_wb.contains(r#"<sheet name="译文" sheetId="2" r:id="rId2"/>"#), "{out_wb}");
    let out_rels = entry_str(&out_path, "xl/_rels/workbook.xml.rels");
    assert!(out_rels.contains(r#"Id="rId2""#) && out_rels.contains(r#"Target="worksheets/sheet2.xml""#));
    let out_ct = entry_str(&out_path, "[Content_Types].xml");
    assert!(out_ct.contains(r#"PartName="/xl/worksheets/sheet2.xml""#));
    // 原 sheet1.xml 字节不动
    assert_eq!(
        entry_bytes(&in_path, "xl/worksheets/sheet1.xml"),
        entry_bytes(&out_path, "xl/worksheets/sheet1.xml")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 附录 sheet 名冲突防御：已有名为「译文」的 sheet → 退让为「译文2」。
#[test]
fn appendix_sheet_name_conflict_defense() {
    let dir = case_dir("appendix_conflict");
    let in_path = dir.join("in.xlsx");
    let wb = concat!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<sheets><sheet name="S1" sheetId="1" r:id="rId1"/>"#,
        r#"<sheet name="译文" sheetId="2" r:id="rId2"/></sheets></workbook>"#
    );
    let rels = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>"#,
        r#"</Relationships>"#
    );
    let sheet1 = worksheet(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>甲</t></is></c></row>"#,
        "",
    );
    let sheet2 = worksheet(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>已有</t></is></c></row>"#,
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", wb.to_string()),
            ("xl/_rels/workbook.xml.rels", rels.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
            ("xl/worksheets/sheet2.xml", sheet2),
        ],
    );

    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(units.len(), 2);
    let translated: Vec<crate::emit::TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("[{}]", u.text)).into())
        .collect();
    let out_path = dir.join("out.xlsx");
    writeback_xlsx(&in_path, &translated, BiStrategy::OriginalPlusAppendix, &out_path).unwrap();

    let doc = parse_doc(&out_path);
    assert_eq!(doc.pages.len(), 3);
    assert_eq!(doc.pages[1].name.as_deref(), Some("译文"), "既有「译文」不受扰");
    assert_eq!(doc.pages[2].name.as_deref(), Some("译文2"), "冲突退让 +1");
    // 新部件接在既有最大序号（sheet2）之后 = sheet3
    let out_wb = entry_str(&out_path, "xl/workbook.xml");
    assert!(out_wb.contains(r#"<sheet name="译文2" sheetId="3" r:id="rId3"/>"#), "{out_wb}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// merges 表 + 空白译文 + 未匹配 id：合并展开位不误写（自闭合 `<c r="B1"/>`
/// 字节原样）、空白译文视同未提供、未匹配 id 忽略；merges 元信息透传。
#[test]
fn merges_blank_and_unmatched_leave_sheet_intact() {
    let dir = case_dir("merges");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        concat!(
            r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"/><c r="C1"/></row>"#,
            r#"<row r="2"><c r="A2" t="inlineStr"><is><t>甲</t></is></c></row>"#,
        ),
        r#"<mergeCells count="1"><mergeCell ref="A1:C1"/></mergeCells>"#,
    );
    let sst = concat!(
        r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<si><t>标题</t></si></sst>"#
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/sharedStrings.xml", sst.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    // 自闭合空格（B1/C1）不产格：单元流只有标题与甲
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        ["pS1-b0-r0c0", "pS1-b0-r1c0"]
    );

    let out_path = dir.join("out.xlsx");
    write(
        &in_path,
        &out_path,
        &[
            ("pS1-b0-r0c0", "[标题]"),
            ("pS1-b0-r1c0", "   "), // 空白译文：视同未提供
            ("pX-b99", "bogus"),    // 未匹配 id：忽略
        ],
        BiStrategy::TranslationOnly,
    );

    let got = parse_doc(&out_path).pages[0].blocks[0].clone();
    assert_eq!(
        got.table.as_ref().unwrap().rows,
        vec![vec!["[标题]".to_string()], vec!["甲".to_string()]]
    );
    assert_eq!(
        got.meta.get("merges"),
        Some(&crate::model::MetaValue::List(vec!["A1:C1".to_string()])),
        "merges 元信息透传"
    );
    // 合并展开位（自闭合空格）与未译格字节原样
    let out_sheet = entry_str(&out_path, "xl/worksheets/sheet1.xml");
    assert!(out_sheet.contains(r#"<c r="B1"/>"#), "{out_sheet}");
    assert!(out_sheet.contains(r#"<c r="C1"/>"#));
    assert!(out_sheet.contains(r#"<is><t>甲</t></is>"#));
    assert!(out_sheet.contains(r#"<c r="A1" t="inlineStr"><is><t>[标题]</t></is></c>"#));

    let _ = std::fs::remove_dir_all(&dir);
}

/// 全部 id 未匹配：输出与原包逐条目字节一致（透传）。
#[test]
fn unmatched_ids_leave_workbook_untouched() {
    let dir = case_dir("unmatched");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>甲</t></is></c></row>"#,
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );
    let out_path = dir.join("out.xlsx");
    write(&in_path, &out_path, &[("p0-b42", "nope")], BiStrategy::BilingualInline);
    assert_eq!(table_rows(&out_path, 0), table_rows(&in_path, 0));

    let _ = std::fs::remove_dir_all(&dir);
}

/// raw copy 直拷：未触碰二进制部件（伪图片字节，Stored）内容与压缩态
/// 原样直拷（旧实现全部条目重新 deflate 会把 Stored 变 Deflated），
/// 触碰 sheet 正常改写、输出可重解析；目录无临时件残留。
#[test]
fn raw_copy_keeps_binary_parts_verbatim() {
    let dir = case_dir("rawcopy");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        r#"<row r="1"><c r="A1" t="inlineStr"><is><t>甲</t></is></c></row>"#,
        "",
    );
    let image: Vec<u8> = (0..65536usize).map(|i| (i % 249) as u8).collect();
    {
        let f = std::fs::File::create(&in_path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in [
            ("[Content_Types].xml", CT_XML.as_bytes()),
            ("xl/workbook.xml", WB_XML.as_bytes()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(body).unwrap();
        }
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zw.start_file("xl/media/image1.png", stored).unwrap();
        zw.write_all(&image).unwrap();
        zw.finish().unwrap();
    }

    let out_path = dir.join("out.xlsx");
    write(&in_path, &out_path, &[("pS1-b0-r0c0", "[甲]")], BiStrategy::TranslationOnly);

    // 输出可重解析且译文已写入
    assert_eq!(table_rows(&out_path, 0), vec![vec!["[甲]".to_string()]]);

    // 未触碰二进制部件：内容字节一致 + 压缩态原样（raw copy 直拷）
    assert_eq!(
        entry_bytes(&in_path, "xl/media/image1.png"),
        entry_bytes(&out_path, "xl/media/image1.png")
    );
    {
        let mut zout = open_zip(&out_path).unwrap();
        assert_eq!(
            zout.by_name("xl/media/image1.png").unwrap().compression(),
            zip::CompressionMethod::Stored,
            "未触碰部件压缩态直拷"
        );
        let zin = open_zip(&in_path).unwrap();
        assert_eq!(zout.len(), zin.len(), "条目数不变");
    }

    // 原子落盘收尾：目录无临时件残留
    let residue: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp-"))
        .collect();
    assert!(residue.is_empty(), "{residue:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 文本守卫（格位同款）：格文本 ≠ 单元文本 → 不命中并记报告（宁漏勿
/// 错）；位置配对是权威，文本守卫只把关写不写。写入计数发生在改写分支，
/// 配对层不计数。
#[test]
fn text_guard_skips_mismatched_slot() {
    let unit = |id: &str, text: &str| crate::emit::TranslationUnit {
        id: id.to_string(),
        page: Some("S1".to_string()),
        kind: BlockKind::Table,
        text: text.to_string(),
        source: crate::model::BlockSource::Native,
        confidence: None,
        lang: None,
        chapter: None,
        header: false,
        running: false,
        source_token: None,
    };
    let pairs: Vec<crate::emit::TranslationPair> = [("pS1-b0-r0c0", "格译文")]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()).into())
        .collect();
    let map = pair_map(&pairs);

    let slots = [CellSlot {
        sheet: 0,
        span: (0, 0),
        s_attr: None,
        text: "格文本".to_string(),
        writable: true,
        a1: "A1".to_string(),
    }];
    let mut report = crate::writeback::WritebackReport::default();
    assert!(
        matched_translations(&slots, &[unit("pS1-b0-r0c0", "单元文本")], &map, &mut report)
            .is_empty(),
        "文本不一致的格不写"
    );
    assert_eq!(
        report.skipped,
        vec![("pS1-b0-r0c0".to_string(), "文本守卫不一致".to_string())]
    );

    // 反例：文本一致时照常命中（配对层不产 written——计数在改写分支）
    let mut report2 = crate::writeback::WritebackReport::default();
    let got = matched_translations(&slots, &[unit("pS1-b0-r0c0", "格文本")], &map, &mut report2);
    assert_eq!(got, vec![(0, "格译文")]);
    assert_eq!(report2.written, 0);
    assert!(report2.skipped.is_empty());
}

/// ref 换算双向：`AA`/`AZ`/`ZZ` 多字母列与解析侧 `col_from_ref` 互逆。
#[test]
fn col_ref_roundtrip() {
    for (col, want) in [(0usize, "A"), (25, "Z"), (26, "AA"), (27, "AB"), (51, "AZ"), (701, "ZZ")] {
        assert_eq!(col_to_ref(col), want);
        assert_eq!(col_from_ref(&format!("{want}1")), col, "{want} 往返");
    }
}

// -------------------------------------------------------------------------
// 译文对（TranslationPair）源校验 + 回写报告
// -------------------------------------------------------------------------

/// 源校验金测①：格单元 `source` 与当前（④）文本一致 → 写入照常，
/// sheet XML 与无源形态（`source: None`）逐字节一致，报告相同——迁移
/// 不改变一致源的输出。
#[test]
fn source_match_writes_identical_to_unchecked() {
    let dir = case_dir("src-match");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        concat!(
            r#"<row r="1"><c r="A1" t="s"><v>0</v></c></row>"#,
            r#"<row r="2"><c r="A2" t="inlineStr"><is><t>华东</t></is></c></row>"#,
        ),
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/sharedStrings.xml", SST_XML.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    // 单元流：共享串格 r0c0=名称、内联串格 r1c0=华东
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        ["pS1-b0-r0c0", "pS1-b0-r1c0"]
    );

    // ①侧源文本 = 提取侧单元文本（逐字一致）
    let out_path = dir.join("out.xlsx");
    let rep = write_src(
        &in_path,
        &out_path,
        &[("pS1-b0-r0c0", "名称", "[名称]"), ("pS1-b0-r1c0", "华东", "[华东]")],
        BiStrategy::TranslationOnly,
    );
    let out_path_plain = dir.join("out-plain.xlsx");
    let rep_plain = write(
        &in_path,
        &out_path_plain,
        &[("pS1-b0-r0c0", "[名称]"), ("pS1-b0-r1c0", "[华东]")],
        BiStrategy::TranslationOnly,
    );

    assert_eq!(
        entry_bytes(&out_path, "xl/worksheets/sheet1.xml"),
        entry_bytes(&out_path_plain, "xl/worksheets/sheet1.xml"),
        "源一致：与无源形态逐字节等价"
    );
    assert_eq!(rep, rep_plain);
    assert_eq!(rep.written, 2);
    assert!(rep.skipped.is_empty());
    assert_eq!(
        table_rows(&out_path, 0),
        vec![vec!["[名称]".to_string()], vec!["[华东]".to_string()]]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 源校验金测②：格单元 `source` 与当前文本不一致（模拟①→④之间文件
/// 被改）→ 该格跳过：`<c>` 元素字节原样（共享串引用不动，重解析仍是
/// 原值），skipped 记 id 与原因；源一致的格照常 inlineStr 化。
#[test]
fn source_mismatch_keeps_shared_string_cell() {
    let dir = case_dir("src-mismatch");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>"#,
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/sharedStrings.xml", SST_XML.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    let out_path = dir.join("out.xlsx");
    let rep = write_src(
        &in_path,
        &out_path,
        &[
            // A1 ①侧记下的源文本与文件里现在的共享串不同（锚点指向了
            // 别的文本——写下去就是静默错位写，必须拦下）
            ("pS1-b0-r0c0", "提取时的旧表头", "[名称]"),
            ("pS1-b0-r0c1", "数量", "[数量]"),
        ],
        BiStrategy::TranslationOnly,
    );

    assert_eq!(rep.written, 1, "只有源一致的格写入");
    assert_eq!(
        rep.skipped,
        vec![(
            "pS1-b0-r0c0".to_string(),
            "源文本不一致（提取后文件已变更）".to_string()
        )]
    );

    // 源不符的格保持共享串原值：`<c>` 字节原样、sharedStrings.xml 不动；
    // 源一致的格照常替换
    let out_sheet = entry_str(&out_path, "xl/worksheets/sheet1.xml");
    assert!(out_sheet.contains(r#"<c r="A1" t="s"><v>0</v></c>"#), "{out_sheet}");
    assert!(out_sheet.contains(r#"<c r="B1" t="inlineStr"><is><t>[数量]</t></is></c>"#));
    assert_eq!(
        entry_bytes(&in_path, "xl/sharedStrings.xml"),
        entry_bytes(&out_path, "xl/sharedStrings.xml")
    );
    // 重解析：A1 仍是共享串原值
    assert_eq!(
        table_rows(&out_path, 0),
        vec![vec!["名称".to_string(), "[数量]".to_string()]]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 报告计数金测：整数格（文本相等 → 改写分支可写判据拦截）与日期格
/// （XML 形态 ≠ 格式化串 → 文本守卫按不可写归因类型守卫）的译文都记
/// skipped；字符格写入计 written——计数逐项对账。
#[test]
fn report_counts_numeric_guard_skips() {
    let dir = case_dir("report");
    let in_path = dir.join("in.xlsx");
    let sheet1 = worksheet(
        concat!(
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t>华东</t></is></c><c r="B1" t="n"><v>220</v></c></row>"#,
            r#"<row r="2"><c r="A2" s="1" t="n"><v>45292</v></c></row>"#,
        ),
        "",
    );
    build_xlsx(
        &in_path,
        &[
            ("xl/workbook.xml", WB_XML.to_string()),
            ("xl/_rels/workbook.xml.rels", WB_RELS.to_string()),
            ("xl/styles.xml", STYLES_XML.to_string()),
            ("xl/worksheets/sheet1.xml", sheet1),
        ],
    );

    // 单元流：华东（字符格）、220（数字格规整串）、日期（格式化串）
    let units = to_translation_units(&parse_doc(&in_path));
    assert_eq!(units.len(), 3);
    assert_eq!(units[0].text, "华东");
    assert_eq!(units[1].text, "220");
    assert!(units[2].text.contains("24"), "日期格按解析侧格式化：{}", units[2].text);

    // 三格全喂译文（源 = 单元文本）：两格数值类应被守卫拦下
    let pairs: Vec<crate::emit::TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), u.text.clone(), format!("[{}]", u.text)).into())
        .collect();
    let out_path = dir.join("out.xlsx");
    let report = writeback_xlsx(&in_path, &pairs, BiStrategy::TranslationOnly, &out_path).unwrap();

    assert_eq!(report.written, 1, "只有字符格写入");
    assert_eq!(
        report.skipped,
        vec![
            // 日期格：配对阶段文本守卫即不等（XML 形态 vs 格式化串），
            // 不可写 → 归因类型守卫
            (
                "pS1-b0-r1c0".to_string(),
                "数值/日期/布尔/错误格不可写（类型守卫）".to_string()
            ),
            // 整数格：文本守卫相等，改写分支可写判据拦截
            (
                "pS1-b0-r0c1".to_string(),
                "数值/日期/布尔/错误格不可写（类型守卫）".to_string()
            ),
        ]
    );

    // 落盘对账：字符格替换、数值/日期格字节原样
    let out_sheet = entry_str(&out_path, "xl/worksheets/sheet1.xml");
    assert!(out_sheet.contains(r#"<c r="A1" t="inlineStr"><is><t>[华东]</t></is></c>"#), "{out_sheet}");
    assert!(out_sheet.contains(r#"<c r="B1" t="n"><v>220</v></c>"#));
    assert!(out_sheet.contains(r#"<c r="A2" s="1" t="n"><v>45292</v></c>"#));

    let _ = std::fs::remove_dir_all(&dir);
}
