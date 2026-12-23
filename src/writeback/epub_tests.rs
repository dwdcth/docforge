use super::*;
use crate::plugin::ParseCapability as _;
use std::io::{Read as _, Write as _};
use std::path::PathBuf;

use crate::backends::epub::read_epub;
use crate::emit::to_translation_units;
use crate::model::BlockKind::{Heading, List, Paragraph, Table};

const CONTAINER: &str = r#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

const NAV: &str = r#"<?xml version="1.0"?>
<html xmlns="http://www.w3.org/1999/xhtml"><body>
<nav epub:type="toc" xmlns:epub="http://www.idpf.org/2007/ops">
  <ol>
<li><a href="text/ch1.xhtml">第一章</a></li>
<li><a href="text/ch2.xhtml">第二章</a></li>
  </ol>
</nav></body></html>"#;

/// ch1：单节文档（坍缩页）；含表格——坍缩形态下表格文本并入段落单元、
/// 格单元不存在（见模块头「单节坍缩边界」）。
const CH1: &str = "<html><body><h1>第一章</h1><p>正文一。</p><p>正文二。</p>\
<table><tr><td>格甲</td><td>格乙</td></tr></table></body></html>";
/// ch2：两个 h2 → 切节页。
const CH2: &str = "<html><body><h2>甲节</h2><p>甲正文，段落测试。</p>\
<h2>乙节</h2><ul><li>要点一。</li><li>要点二。</li></ul></body></html>";
/// ch3：两个 h2 → 切节页；首节含表格（格级回写目标，colspan 行无展开）。
const CH3: &str = "<html><body><h2>参数节</h2><p>如下表所示。</p>\
<table><tr><th>名称</th><th>单位</th></tr>\
<tr><td>电压</td><td>伏</td></tr>\
<tr><td colspan=\"2\">跨列说明</td></tr></table>\
<h2>结论节</h2><p>综上各条。</p></body></html>";
/// ch1/ch2 带 head 样式表的变体（alternating 的 CSS 同目录收益断言；
/// head 在 SKIP_TAGS，块流与单元 id 与 CH1/CH2 完全同口径）。样式表在
/// OEBPS/style.css，章文件在 OEBPS/text/ ⇒ 相对 href = ../style.css。
const CH1_CSS: &str = "<html><head><title>c1</title>\
<link rel=\"stylesheet\" type=\"text/css\" href=\"../style.css\"/></head>\
<body><h1>第一章</h1><p>正文一。</p><p>正文二。</p></body></html>";
const CH2_CSS: &str = "<html><head><title>c2</title>\
<link rel=\"stylesheet\" type=\"text/css\" href=\"../style.css\"/></head>\
<body><h2>甲节</h2><p>甲正文，段落测试。</p>\
<h2>乙节</h2><ul><li>要点一。</li><li>要点二。</li></ul></body></html>";
/// 样式表条目（build_epub_parts_in 的 extra 注入件，配 CH*_CSS 用）。
const CSS_ITEM: &str = r#"<item id="css" href="style.css" media-type="text/css"/>"#;
const STYLE_CSS: &str = "body { font-family: serif; }";

fn case_dir(case: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "docforge_writeback_epub_{}_{}",
        std::process::id(),
        case
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// N 章 epub：manifest/spine 按 chs 动态生成（ch{i} → text/ch{i}.xhtml；
/// 章名 nav 只给前两章，后续章页名走文档内标题口径）。
fn build_epub_parts(dir: &Path, chs: &[&str]) -> PathBuf {
    build_epub_parts_in(dir, chs, "", &[])
}

/// [`build_epub_parts`] 的带注入变体（alternating 测试用）：`extra_manifest`
/// 追加 manifest 条目（样式表 / id 撞名防御件），`extra_files` 追加
/// ZIP 条目。
fn build_epub_parts_in(
    dir: &Path,
    chs: &[&str],
    extra_manifest: &str,
    extra_files: &[(&str, &str)],
) -> PathBuf {
    let path = dir.join("book.epub");
    let f = std::fs::File::create(&path).unwrap();
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default();
    let mut put = |name: &str, body: &str| {
        zw.start_file(name, opts).unwrap();
        zw.write_all(body.as_bytes()).unwrap();
    };
    let mut items = (1..=chs.len())
        .map(|i| {
            format!(
                r#"<item id="ch{i}" href="text/ch{i}.xhtml" media-type="application/xhtml+xml"/>"#
            )
        })
        .collect::<Vec<_>>()
        .join("\n    ");
    if !extra_manifest.is_empty() {
        items.push_str("\n    ");
        items.push_str(extra_manifest);
    }
    let spine = (1..=chs.len())
        .map(|i| format!(r#"<itemref idref="ch{i}"/>"#))
        .collect::<Vec<_>>()
        .join("\n    ");
    let opf = format!(
        r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>测试书</dc:title>
<dc:language>zh</dc:language>
  </metadata>
  <manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
{items}
  </manifest>
  <spine>
{spine}
  </spine>
</package>"#
    );
    put("mimetype", "application/epub+zip");
    put("META-INF/container.xml", CONTAINER);
    put("OEBPS/content.opf", &opf);
    put("OEBPS/nav.xhtml", NAV);
    for (i, ch) in chs.iter().enumerate() {
        put(&format!("OEBPS/text/ch{}.xhtml", i + 1), ch);
    }
    for (name, body) in extra_files {
        put(name, body);
    }
    zw.finish().unwrap();
    path
}

fn build_epub(dir: &Path, ch1: &str, ch2: &str) -> PathBuf {
    build_epub_parts(dir, &[ch1, ch2])
}

/// 提取侧同管线（EpubRawBackend + EpubPlugin::assemble）。
fn parse_doc(path: &Path) -> crate::model::Document {
    let raw = EpubRawBackend::default()
        .parse(path)
        .unwrap();
    EpubPlugin.assemble(&raw)
}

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
    let pairs: Vec<crate::emit::TranslationPair> = tr
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()).into())
        .collect();
    writeback_epub(in_path, &pairs, strategy, out_path).unwrap()
}

/// alternating 便捷入口（与 write 同款）。
fn alternating_write(in_path: &Path, out_path: &Path, tr: &[(&str, &str)]) -> WritebackReport {
    let pairs: Vec<crate::emit::TranslationPair> = tr
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()).into())
        .collect();
    writeback_epub_alternating(in_path, &pairs, out_path).unwrap()
}

/// 读 ZIP 条目为字符串（UTF-8 断言件）。
fn zip_entry_string(path: &Path, name: &str) -> String {
    let mut zip = open_zip(path).unwrap();
    let mut s = String::new();
    zip.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

/// ZIP 是否含某条目名。
fn zip_has_entry(path: &Path, name: &str) -> bool {
    let mut zip = open_zip(path).unwrap();
    (0..zip.len()).any(|i| zip.by_index(i).unwrap().name().unwrap() == name)
}

/// OPF spine 的 itemref idref 序（alternating 的翻页序断言）。
fn spine_idrefs(opf: &str) -> Vec<String> {
    let mut reader = Reader::from_str(opf);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                if e.local_name().as_ref() == "itemref" {
                    if let Some(id) = xml_attr(e, "idref") {
                        out.push(id);
                    }
                }
            }
            Ok(Event::Eof) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

/// 把某条目字节整体换掉（OPF 非 UTF-8 拒绝测试的畸形书构造）。
fn replace_zip_entry(in_path: &Path, out_path: &Path, name: &str, data: &[u8]) {
    let mut zin = open_zip(in_path).unwrap();
    let f = std::fs::File::create(out_path).unwrap();
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..zin.len() {
        let mut f = zin.by_index(i).unwrap();
        let n = f.name().unwrap().to_string();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        zw.start_file(n.as_str(), opts).unwrap();
        if n == name {
            zw.write_all(data).unwrap();
        } else {
            zw.write_all(&buf).unwrap();
        }
    }
    zw.finish().unwrap();
}

/// 向既有 zip 末尾追加一个二进制条目（raw copy 测试注入伪图片部件用；
/// 既有条目原样搬入新包后 rename 回原路径）。
fn append_zip_entry(path: &Path, name: &str, data: &[u8]) {
    let mut zin = open_zip(path).unwrap();
    let tmp = path.with_extension("append.tmp");
    let f = std::fs::File::create(&tmp).unwrap();
    let mut zw = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..zin.len() {
        let mut e = zin.by_index(i).unwrap();
        let n = e.name().unwrap().to_string();
        let mut buf = Vec::new();
        e.read_to_end(&mut buf).unwrap();
        zw.start_file(n.as_str(), opts).unwrap();
        zw.write_all(&buf).unwrap();
    }
    zw.start_file(name, zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)).unwrap();
    zw.write_all(data).unwrap();
    zw.finish().unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

/// 金测（核心验收）：BilingualInline 往返 —— 坍缩页插在最后非空块后、
/// 切节页逐块原/译交错、表格不受扰、未匹配 id 忽略、mimetype 仍居首。
#[test]
fn roundtrip_bilingual_inline() {
    let dir = case_dir("inline");
    let in_path = build_epub(&dir, CH1, CH2);
    let out_path = dir.join("out.epub");

    // 提取侧 id 口径（页名 = 章名；乙节两个 li 各一单元）
    assert_eq!(
        unit_ids(&in_path),
        ["p第一章-b0", "p甲节-b0", "p乙节-b0", "p乙节-b1"]
    );

    write(
        &in_path,
        &out_path,
        &[
            ("p第一章-b0", "Chapter 1"),
            ("p甲节-b0", "Section A body."),
            ("p乙节-b0", "Point one."),
            ("p乙节-b1", "Point two."),
            ("p不存在-b0", "bogus"), // 未匹配 id：忽略
        ],
        BiStrategy::BilingualInline,
    );

    // 书 API（保留结构化块）：原/译交错
    let book = read_epub(&out_path).unwrap();
    let titles: Vec<&str> = book.chapters.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["第一章", "甲节", "乙节"]);

    let ch1 = &book.chapters[0].blocks;
    let kinds: Vec<BlockKind> = ch1.iter().map(|b| b.kind).collect();
    assert_eq!(kinds, [Heading, Paragraph, Paragraph, Table, Paragraph]);
    assert_eq!(ch1[3].content, "格甲 | 格乙", "表格不受扰");
    assert_eq!(
        ch1[3].table.as_ref().unwrap().rows,
        vec![vec!["格甲".to_string(), "格乙".to_string()]]
    );
    assert_eq!(ch1[4].content, "Chapter 1", "坍缩页译文插在最后非空块（表格）后");

    let jia = &book.chapters[1].blocks;
    assert_eq!(
        jia.iter().map(|b| b.content.as_str()).collect::<Vec<_>>(),
        ["甲正文，段落测试。", "Section A body."]
    );
    let yi = &book.chapters[2].blocks;
    assert_eq!(
        yi.iter().map(|b| (b.kind, b.content.as_str())).collect::<Vec<_>>(),
        [
            (List, "要点一。"),
            (Paragraph, "Point one."),
            (List, "要点二。"),
            (Paragraph, "Point two."),
        ]
    );

    // mimetype 仍为首条目且 Stored；条目数不变
    let mut zin = open_zip(&in_path).unwrap();
    let mut zout = open_zip(&out_path).unwrap();
    assert_eq!(zout.len(), zin.len());
    assert_eq!(zout.by_index(0).unwrap().name().unwrap(), "mimetype");
    assert_eq!(
        zout.by_index(0).unwrap().compression(),
        zip::CompressionMethod::Stored
    );
    // 未改写的条目字节透传（nav.xhtml）
    let mut a = String::new();
    let mut b = String::new();
    zin.by_name("OEBPS/nav.xhtml")
        .unwrap()
        .read_to_string(&mut a)
        .unwrap();
    zout.by_name("OEBPS/nav.xhtml")
        .unwrap()
        .read_to_string(&mut b)
        .unwrap();
    assert_eq!(a, b);

    let _ = std::fs::remove_dir_all(&dir);
}

/// TranslationOnly：坍缩页首块换译文、其余可翻译块清空（Document 口径：
/// 页文本 = 译文）；切节页逐块替换；未翻译单元原样。
#[test]
fn translation_only_replaces_text() {
    let dir = case_dir("tonly");
    // ch1 不放表格：坍缩单元的全部贡献块都是可翻译块（简化口径的干净路径）
    let ch1 = "<html><body><h1>第一章</h1><p>正文一。</p><p>正文二。</p></body></html>";
    let in_path = build_epub(&dir, ch1, CH2);
    let out_path = dir.join("out.epub");
    write(
        &in_path,
        &out_path,
        &[
            ("p第一章-b0", "Chapter 1"),
            ("p甲节-b0", "Section A body."),
            ("p乙节-b0", "Point one."),
        ],
        BiStrategy::TranslationOnly,
    );

    let doc = parse_doc(&out_path);
    assert_eq!(doc.pages.len(), 3);
    // 坍缩页：h1 换译文、两个 p 清空 → 页块 = 单段译文
    assert_eq!(doc.pages[0].name.as_deref(), Some("第一章"));
    assert_eq!(doc.pages[0].blocks.len(), 1);
    assert_eq!(doc.pages[0].blocks[0].content, "Chapter 1");
    // 切节页：逐块替换
    assert_eq!(doc.pages[1].blocks[0].content, "Section A body.");
    assert_eq!(doc.pages[2].blocks[0].content, "Point one.");
    assert_eq!(doc.pages[2].blocks[1].content, "要点二。", "未翻译单元原样");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 全部 id 未匹配：输出与输入的 Document 解析逐块一致（透传）。
#[test]
fn unmatched_ids_leave_book_untouched() {
    let dir = case_dir("unmatched");
    let in_path = build_epub(&dir, CH1, CH2);
    let out_path = dir.join("out.epub");
    write(
        &in_path,
        &out_path,
        &[("p不存在-b9", "nope")],
        BiStrategy::BilingualInline,
    );
    assert_eq!(parse_doc(&out_path), parse_doc(&in_path));
    let _ = std::fs::remove_dir_all(&dir);
}

/// raw copy 直拷：未触碰二进制条目（伪图片字节，Stored）内容与压缩态
/// 原样透传（旧实现全部条目重新 deflate 会把 Stored 变 Deflated），触碰
/// 条目已改写，mimetype 仍居首且强制 Stored；目录无临时件残留。
#[test]
fn raw_copy_keeps_binary_entries_verbatim() {
    let dir = case_dir("rawcopy");
    let in_path = build_epub(&dir, CH1, CH2);
    let image: Vec<u8> = (0..65536usize).map(|i| (i % 253) as u8).collect();
    append_zip_entry(&in_path, "OEBPS/pic.bin", &image);

    let out_path = dir.join("out.epub");
    write(
        &in_path,
        &out_path,
        &[("p第一章-b0", "Chapter 1")],
        BiStrategy::BilingualInline,
    );

    // 输出可重解析且译文写入（CH1 是单节坍缩形态：译文 append 后重解析
    // 仍坍缩成一段，断言按页文本包含而非独立块）
    let doc = parse_doc(&out_path);
    assert!(
        doc.pages[0].text.contains("Chapter 1"),
        "触碰条目已改写：{:?}",
        doc.pages[0].text
    );

    // 未触碰二进制条目：内容字节一致 + 压缩态原样（raw copy 直拷）
    let mut zin = open_zip(&in_path).unwrap();
    let mut zout = open_zip(&out_path).unwrap();
    assert_eq!(zout.len(), zin.len(), "条目数不变");
    let mut a = Vec::new();
    zin.by_name("OEBPS/pic.bin").unwrap().read_to_end(&mut a).unwrap();
    let mut b = Vec::new();
    zout.by_name("OEBPS/pic.bin").unwrap().read_to_end(&mut b).unwrap();
    assert_eq!(a, b);
    assert_eq!(
        zout.by_name("OEBPS/pic.bin").unwrap().compression(),
        zip::CompressionMethod::Stored,
        "未触碰条目压缩态直拷"
    );
    // mimetype 仍居首且强制 Stored
    assert_eq!(zout.by_index(0).unwrap().name().unwrap(), "mimetype");
    assert_eq!(
        zout.by_index(0).unwrap().compression(),
        zip::CompressionMethod::Stored
    );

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

/// OriginalPlusAppendix：正文不动，最后 spine 文档 </body> 前追加
/// 「译文」小节（h2 标题 + 全部译文段，单元序）。
#[test]
fn appendix_appends_to_last_spine_doc() {
    let dir = case_dir("appendix");
    let in_path = build_epub(&dir, CH1, CH2);
    let out_path = dir.join("out.epub");
    write(
        &in_path,
        &out_path,
        &[
            ("p第一章-b0", "Chapter 1"),
            ("p甲节-b0", "Section A body."),
            ("p乙节-b0", "Point one."),
            ("p乙节-b1", "Point two."),
        ],
        BiStrategy::OriginalPlusAppendix,
    );

    // 前两个 spine 文档不动
    let raw_in = EpubRawBackend::default()
        .parse(&in_path)
        .unwrap();
    let raw_out = EpubRawBackend::default()
        .parse(&out_path)
        .unwrap();
    assert_eq!(raw_in.pages[0].items[0].text, raw_out.pages[0].items[0].text);

    // ch2 末尾追加 h2「译文」+ 4 段
    let ch2_out = &raw_out.pages[1].items[0].text;
    assert!(ch2_out.contains("<h2>译文</h2>"));
    for tr in ["Chapter 1", "Section A body.", "Point one.", "Point two."] {
        assert!(ch2_out.contains(&format!("<p>{tr}</p>")), "{tr} in appendix");
    }
    assert!(ch2_out.contains("要点一。"), "正文不动");
    let body_end = ch2_out.rfind("</body>").unwrap();
    let h2 = ch2_out.find("<h2>译文</h2>").unwrap();
    assert!(h2 < body_end, "附录在 </body> 之前");
    // 重解析：原三页内容不变；追加的 h2「译文」自开新节 → 第 4 页
    let doc = parse_doc(&out_path);
    assert_eq!(doc.pages.len(), 4);
    assert_eq!(doc.pages[0].blocks[0].content, "第一章\n\n正文一。\n\n正文二。\n\n格甲 | 格乙");
    assert_eq!(doc.pages[1].blocks[0].content, "甲正文，段落测试。");
    assert_eq!(doc.pages[2].blocks[0].content, "要点一。");
    assert_eq!(doc.pages[2].blocks[1].content, "要点二。");
    assert_eq!(doc.pages[3].name.as_deref(), Some("译文"));
    assert_eq!(
        doc.pages[3]
            .blocks
            .iter()
            .map(|b| b.content.as_str())
            .collect::<Vec<_>>(),
        ["Chapter 1", "Section A body.", "Point one.", "Point two."]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 表格格级回写（wave2 金测，切节页）：TranslationOnly 全格替换——格单元
/// 全译后重解析，格文本 == 译文；colspan 行无展开（跨列文本落 (r,0)、
/// 无续位）；单节坍缩页（ch1）不产格单元，表格文本随坍缩段原样。
#[test]
fn table_cells_translation_only_sectioned() {
    let dir = case_dir("cell-tonly");
    let in_path = build_epub_parts(&dir, &[CH1, CH2, CH3]);
    let out_path = dir.join("out.epub");

    // ch1 坍缩：无格单元（坍缩边界）；ch3 切节：表格按格展开，
    // 空格不发单元、单字符格照收、colspan 行只占 (r,0)
    assert_eq!(
        unit_ids(&in_path),
        [
            "p第一章-b0",
            "p甲节-b0",
            "p乙节-b0",
            "p乙节-b1",
            "p参数节-b0",
            "p参数节-b1-r0c0",
            "p参数节-b1-r0c1",
            "p参数节-b1-r1c0",
            "p参数节-b1-r1c1",
            "p参数节-b1-r2c0",
            "p结论节-b0",
        ]
    );

    write(
        &in_path,
        &out_path,
        &[
            ("p参数节-b0", "See the table."),
            ("p参数节-b1-r0c0", "Name"),
            ("p参数节-b1-r0c1", "Unit"),
            ("p参数节-b1-r1c0", "Voltage"),
            ("p参数节-b1-r1c1", "V"),
            ("p参数节-b1-r2c0", "Spanning note"),
            ("p结论节-b0", "As shown above."),
        ],
        BiStrategy::TranslationOnly,
    );

    let doc = parse_doc(&out_path);
    assert_eq!(doc.pages.len(), 5);
    // ch1 坍缩页：未喂译文，表格文本随坍缩段原样
    assert_eq!(
        doc.pages[0].blocks[0].content,
        "第一章\n\n正文一。\n\n正文二。\n\n格甲 | 格乙"
    );
    // 参数节（切节页）：段落替换 + 表格格全替换（colspan 行落 (r,0) 单格）
    assert_eq!(doc.pages[3].blocks[0].content, "See the table.");
    let rows = &doc.pages[3].blocks[1].table.as_ref().unwrap().rows;
    assert_eq!(
        rows,
        &vec![
            vec!["Name".to_string(), "Unit".to_string()],
            vec!["Voltage".to_string(), "V".to_string()],
            vec!["Spanning note".to_string()],
        ]
    );
    assert_eq!(doc.pages[4].blocks[0].content, "As shown above.");

    let _ = std::fs::remove_dir_all(&dir);
}

/// BilingualInline 格内对照 + OriginalPlusAppendix 附录排除（切节页）：
/// 格内 `<br class="docforge-tr"/>` 分隔原/译（重解析为原/译直连拼接）、
/// 未命中格原样；格译文不进附录（附录只收段落类）、表格原样。
#[test]
fn table_cells_inline_and_appendix_sectioned() {
    let dir = case_dir("cell-inline");
    let in_path = build_epub_parts(&dir, &[CH1, CH2, CH3]);

    // BilingualInline：只给电压格译文 → 该格 br 对照，其余格原样
    let out_path = dir.join("inline.epub");
    write(
        &in_path,
        &out_path,
        &[("p参数节-b1-r1c0", "Voltage")],
        BiStrategy::BilingualInline,
    );
    let raw_out = EpubRawBackend::default()
        .parse(&out_path)
        .unwrap();
    let ch3 = &raw_out.pages[2].items[0].text;
    assert!(
        ch3.contains(r#"<td>电压<br class="docforge-tr"/>Voltage</td>"#),
        "格内 br 对照插在格内容终点：{ch3}"
    );
    assert!(ch3.contains("<td>伏</td>"), "未命中格原样：{ch3}");
    let book = read_epub(&out_path).unwrap();
    let tbl = book.chapters[3].blocks[1].table.as_ref().unwrap();
    assert_eq!(
        tbl.rows[1],
        vec!["电压Voltage".to_string(), "伏".to_string()],
        "重解析：格文本原/译直连（br 不拆格）"
    );
    assert_eq!(tbl.rows[0], vec!["名称".to_string(), "单位".to_string()]);

    // OriginalPlusAppendix：格译文不进附录（附录只收段落类），表格原样
    let out2 = dir.join("appendix.epub");
    write(
        &in_path,
        &out2,
        &[
            ("p参数节-b0", "See the table."),
            ("p参数节-b1-r1c0", "Voltage"),
        ],
        BiStrategy::OriginalPlusAppendix,
    );
    let raw_out2 = EpubRawBackend::default()
        .parse(&out2)
        .unwrap();
    // 附录落在最后 spine 文档（ch3，表格所在部件）；表格原样、格译文
    // 不入正文也不入附录（附录只收段落类）
    let raw_in = EpubRawBackend::default()
        .parse(&in_path)
        .unwrap();
    let ch3_out = &raw_out2.pages[2].items[0].text;
    assert!(ch3_out.contains("<p>See the table.</p>"), "段落译文进附录");
    assert!(!ch3_out.contains("Voltage"), "格译文不进附录：{ch3_out}");
    assert!(ch3_out.contains("<td>电压</td>"), "表格原样");
    let body_end = ch3_out.rfind("</body>").unwrap();
    let h2 = ch3_out.find("<h2>译文</h2>").unwrap();
    assert!(h2 < body_end, "附录在 </body> 之前");
    // 其余 spine 文档不动
    assert_eq!(raw_in.pages[0].items[0].text, raw_out2.pages[0].items[0].text);
    assert_eq!(raw_in.pages[1].items[0].text, raw_out2.pages[1].items[0].text);

    let _ = std::fs::remove_dir_all(&dir);
}

// -------------------------------------------------------------------------
// 部件级交替（writeback_epub_alternating）
// -------------------------------------------------------------------------

/// 交替结构金测：spine 序 = 原1/译1/原2/译2，manifest 条目齐且 href 与
/// 包内名 resolve 自洽，全部既有条目字节与输入完全一致（原部件不动），
/// mimetype 仍居首且 Stored。
#[test]
fn alternating_spine_order_and_untouched_originals() {
    let dir = case_dir("alt-structure");
    let in_path = build_epub_parts(&dir, &[CH1, CH2]);
    let out_path = dir.join("out.epub");

    // 与 writeback_epub 完全同一单元流（无新锚点体系）
    assert_eq!(
        unit_ids(&in_path),
        ["p第一章-b0", "p甲节-b0", "p乙节-b0", "p乙节-b1"]
    );

    alternating_write(
        &in_path,
        &out_path,
        &[
            ("p第一章-b0", "Chapter 1"),
            ("p甲节-b0", "Section A body."),
            ("p乙节-b0", "Point one."),
            ("p乙节-b1", "Point two."),
        ],
    );

    // spine 序 = 原1/译1/原2/译2（itemref 原位插入）
    let opf = zip_entry_string(&out_path, "OEBPS/content.opf");
    assert_eq!(spine_idrefs(&opf), ["ch1", "ch1-tr", "ch2", "ch2-tr"]);
    // manifest 条目齐：同目录 href；包内名 = resolve(opf_dir, href)
    assert!(
        opf.contains(
            r#"<item id="ch1-tr" href="text/ch1.tr.xhtml" media-type="application/xhtml+xml"/>"#
        ),
        "{opf}"
    );
    assert!(opf.contains(
        r#"<item id="ch2-tr" href="text/ch2.tr.xhtml" media-type="application/xhtml+xml"/>"#
    ));
    for (href, name) in [
        ("text/ch1.tr.xhtml", "OEBPS/text/ch1.tr.xhtml"),
        ("text/ch2.tr.xhtml", "OEBPS/text/ch2.tr.xhtml"),
    ] {
        assert!(zip_has_entry(&out_path, name), "{name} 存在");
        assert_eq!(
            crate::backends::epub::resolve("OEBPS", href),
            name,
            "manifest href resolve 回包内名"
        );
    }

    // 全部既有条目字节透传——唯二例外是设计内的编辑点：OPF 替换 +
    // 新增译文部件（原 spine 部件 / nav / container / mimetype 均不动）
    let mut zin = open_zip(&in_path).unwrap();
    let mut zout = open_zip(&out_path).unwrap();
    assert_eq!(zout.len(), zin.len() + 2, "只增两个译文部件");
    for i in 0..zin.len() {
        let mut f = zin.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        if name == "OEBPS/content.opf" {
            continue; // 设计内编辑：manifest/spine 插条目（上面已断言内容）
        }
        let mut a = Vec::new();
        f.read_to_end(&mut a).unwrap();
        let mut b = Vec::new();
        zout.by_name(&name).unwrap().read_to_end(&mut b).unwrap();
        assert_eq!(a, b, "{name} 字节透传");
    }
    // mimetype 仍为首条目且 Stored
    assert_eq!(zout.by_index(0).unwrap().name().unwrap(), "mimetype");
    assert_eq!(
        zout.by_index(0).unwrap().compression(),
        zip::CompressionMethod::Stored
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// 译文部件内容：命中单元已替换（坍缩页首块换译、切节页逐块换译）、
/// 未命中单元原样、切节页表格格单元逐格替换；译文部件仍是完整合法
/// XHTML（结构元素保留，重解析页数翻倍）。
#[test]
fn alternating_translation_parts_content() {
    let dir = case_dir("alt-content");
    let in_path = build_epub_parts(&dir, &[CH1, CH2, CH3]);
    let out_path = dir.join("out.epub");
    alternating_write(
        &in_path,
        &out_path,
        &[
            ("p第一章-b0", "Chapter 1"),
            ("p甲节-b0", "Section A body."),
            ("p乙节-b0", "Point one."),
            // p乙节-b1 不喂：未命中单元原样保留
            ("p参数节-b0", "See the table."),
            ("p参数节-b1-r0c0", "Name"),
            ("p参数节-b1-r0c1", "Unit"),
            ("p参数节-b1-r1c0", "Voltage"),
            ("p参数节-b1-r1c1", "V"),
            ("p参数节-b1-r2c0", "Spanning note"),
            ("p结论节-b0", "As shown above."),
        ],
    );

    // ch1 译文部件（坍缩页）：首块换译、其余可翻译块清空；表格是结构块
    //（坍缩页无格单元）原样——部件仍是完整合法 XHTML
    let tr1 = zip_entry_string(&out_path, "OEBPS/text/ch1.tr.xhtml");
    assert!(tr1.contains("<h1>Chapter 1</h1>"), "{tr1}");
    assert!(!tr1.contains("第一章"));
    assert!(!tr1.contains("正文一。"), "非首块文本清空");
    assert!(tr1.contains("<td>格甲</td>"), "表格结构块原样");
    assert!(tr1.contains("</body>"), "完整合法 XHTML");

    // ch2 译文部件（切节页）：逐块替换；未命中的 要点二。 原样
    let tr2 = zip_entry_string(&out_path, "OEBPS/text/ch2.tr.xhtml");
    assert!(tr2.contains("<p>Section A body.</p>"), "{tr2}");
    assert!(tr2.contains("<li>Point one.</li>"));
    assert!(tr2.contains("<li>要点二。</li>"), "未命中单元原样");

    // ch3 译文部件（切节页 + 表格）：格单元逐格替换（colspan 行单格）
    let tr3 = zip_entry_string(&out_path, "OEBPS/text/ch3.tr.xhtml");
    assert!(tr3.contains("<p>See the table.</p>"), "{tr3}");
    assert!(tr3.contains("<th>Name</th>"));
    assert!(tr3.contains("<th>Unit</th>"));
    assert!(tr3.contains("<td>Voltage</td>"));
    assert!(tr3.contains("<td>V</td>"));
    assert!(tr3.contains(r#"<td colspan="2">Spanning note</td>"#));
    assert!(!tr3.contains("电压"), "全格已替换");
    assert!(tr3.contains("<h2>参数节</h2>"), "切节标题不是单元，原样保留");

    // 重解析：spine 部件翻倍（6 = 原3 + 译3）
    let raw = EpubRawBackend::default().parse(&out_path).unwrap();
    assert_eq!(raw.pages.len(), 6);

    let _ = std::fs::remove_dir_all(&dir);
}

/// CSS 同目录收益：译文部件 head 的 stylesheet 相对 href 与原部件相同
///（head 原样透传，无相对路径重算），且指向包内存在的条目。
#[test]
fn alternating_translation_parts_keep_stylesheet() {
    let dir = case_dir("alt-css");
    let in_path =
        build_epub_parts_in(&dir, &[CH1_CSS, CH2_CSS], CSS_ITEM, &[("OEBPS/style.css", STYLE_CSS)]);
    let out_path = dir.join("out.epub");
    // head 在 SKIP_TAGS：单元 id 与无 head 版本完全同口径
    assert_eq!(
        unit_ids(&in_path),
        ["p第一章-b0", "p甲节-b0", "p乙节-b0", "p乙节-b1"]
    );
    alternating_write(
        &in_path,
        &out_path,
        &[
            ("p第一章-b0", "Chapter 1"),
            ("p甲节-b0", "Section A body."),
            ("p乙节-b0", "Point one."),
            ("p乙节-b1", "Point two."),
        ],
    );

    let link = r#"href="../style.css""#;
    for name in [
        "OEBPS/text/ch1.xhtml",
        "OEBPS/text/ch1.tr.xhtml",
        "OEBPS/text/ch2.xhtml",
        "OEBPS/text/ch2.tr.xhtml",
    ] {
        let s = zip_entry_string(&out_path, name);
        assert!(s.contains(link), "{name} 样式表 href 与原部件相同：{s}");
    }
    assert!(zip_has_entry(&out_path, "OEBPS/style.css"), "href 指向存在的条目");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 无命中不插译文部件（防「相同页翻两遍」）：空译文 map → 输出 = 原包
/// 透传（OPF 不膨胀、条目数不变、Document 逐块一致）；部分命中 → 只有
/// 命中的部件插译文部件。
#[test]
fn alternating_no_hit_no_translation_parts() {
    let dir = case_dir("alt-empty");
    let in_path = build_epub_parts(&dir, &[CH1, CH2]);
    let out_path = dir.join("out.epub");

    // 空译文：全书无命中
    alternating_write(&in_path, &out_path, &[]);
    let opf = zip_entry_string(&out_path, "OEBPS/content.opf");
    assert!(!opf.contains("-tr"), "OPF 不膨胀：{opf}");
    assert_eq!(spine_idrefs(&opf), ["ch1", "ch2"]);
    let zin = open_zip(&in_path).unwrap();
    let zout = open_zip(&out_path).unwrap();
    assert_eq!(zout.len(), zin.len(), "无新增条目");
    assert_eq!(parse_doc(&out_path), parse_doc(&in_path), "输出 = 原包");

    // 部分命中：只有 ch1 有译文部件
    let dir2 = case_dir("alt-partial");
    let in2 = build_epub_parts(&dir2, &[CH1, CH2]);
    let out2 = dir2.join("out.epub");
    alternating_write(&in2, &out2, &[("p第一章-b0", "Chapter 1")]);
    let opf2 = zip_entry_string(&out2, "OEBPS/content.opf");
    assert_eq!(spine_idrefs(&opf2), ["ch1", "ch1-tr", "ch2"]);
    assert!(opf2.contains(r#"<item id="ch1-tr" href="text/ch1.tr.xhtml""#));
    assert!(!opf2.contains("ch2-tr"), "未命中部件不插译文部件：{opf2}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

/// id 撞名防御：manifest 已有 id="ch1-tr"（手工件/重复处理形态）→
/// 译文 id 顺延 -tr2，原条目保留、spine 顺序不受扰。
#[test]
fn alternating_manifest_id_collision_defense() {
    let dir = case_dir("alt-idclash");
    let in_path = build_epub_parts_in(
        &dir,
        &[CH1, CH2],
        r#"<item id="ch1-tr" href="extra.xhtml" media-type="application/xhtml+xml"/>"#,
        &[],
    );
    let out_path = dir.join("out.epub");
    alternating_write(
        &in_path,
        &out_path,
        &[
            ("p第一章-b0", "Chapter 1"),
            ("p甲节-b0", "Section A body."),
            ("p乙节-b0", "Point one."),
            ("p乙节-b1", "Point two."),
        ],
    );
    let opf = zip_entry_string(&out_path, "OEBPS/content.opf");
    assert!(
        opf.contains(r#"<item id="ch1-tr2" href="text/ch1.tr.xhtml""#),
        "撞名顺延 -tr2：{opf}"
    );
    assert!(opf.contains(r#"<item id="ch2-tr" href="text/ch2.tr.xhtml""#));
    assert!(
        opf.contains(r#"<item id="ch1-tr" href="extra.xhtml""#),
        "原 ch1-tr 条目保留"
    );
    assert_eq!(spine_idrefs(&opf), ["ch1", "ch1-tr2", "ch2", "ch2-tr"]);

    let _ = std::fs::remove_dir_all(&dir);
}

/// OPF 非 UTF-8（UTF-16LE BOM 件）：alternating 整体拒绝——OPF 是译文
/// 部件的挂载骨架，宁响勿哑（writeback_epub 不动 OPF，无此约束）。
#[test]
fn alternating_rejects_non_utf8_opf() {
    let dir = case_dir("alt-opf-enc");
    let in_path = build_epub_parts(&dir, &[CH1, CH2]);
    let opf = zip_entry_string(&in_path, "OEBPS/content.opf");
    let mut utf16: Vec<u8> = vec![0xFF, 0xFE]; // UTF-16LE BOM（解码链 BOM 段命中）
    for u in opf.encode_utf16() {
        utf16.extend_from_slice(&u.to_le_bytes());
    }
    let bad = dir.join("bad.epub");
    replace_zip_entry(&in_path, &bad, "OEBPS/content.opf", &utf16);
    let out = dir.join("out.epub");
    let pairs: Vec<crate::emit::TranslationPair> =
        vec![("p第一章-b0".to_string(), "Chapter 1".to_string()).into()];
    let err = writeback_epub_alternating(&bad, &pairs, &out).unwrap_err();
    assert!(err.to_string().contains("OPF 非 UTF-8"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}

// -------------------------------------------------------------------------
// 译文对（TranslationPair）源校验 + 报告
// -------------------------------------------------------------------------

/// 源校验一致路径：携带①侧源文本（= to_translation_units 文本）的译文
/// 对，全部包内条目与不带源（迁移前 `(id, 译文)` 形态）逐字节等价；
/// written 计数齐全（含格），无跳过。
#[test]
fn source_validated_pairs_produce_identical_output() {
    let dir = case_dir("src-ok");
    let in_path = build_epub_parts(&dir, &[CH1, CH2, CH3]);
    let units = to_translation_units(&parse_doc(&in_path));

    let a = dir.join("a.epub");
    let b = dir.join("b.epub");
    // 不带源：`(id, 译文)` 二元组 From（= 迁移前形态）
    let plain: Vec<crate::emit::TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("译·{}", u.text)).into())
        .collect();
    let rep_plain = writeback_epub(&in_path, &plain, BiStrategy::TranslationOnly, &a).unwrap();

    // 带一致源文本：`(id, 源, 译文)` 三元组 From
    let checked: Vec<crate::emit::TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), u.text.clone(), format!("译·{}", u.text)).into())
        .collect();
    let rep_checked =
        writeback_epub(&in_path, &checked, BiStrategy::TranslationOnly, &b).unwrap();

    // 全部条目逐字节一致（改写件 + 透传件都覆盖，条目序同）
    let mut za = open_zip(&a).unwrap();
    let mut zb = open_zip(&b).unwrap();
    assert_eq!(za.len(), zb.len());
    for i in 0..za.len() {
        let name = za.by_index(i).unwrap().name().unwrap().to_string();
        let mut ba = Vec::new();
        za.by_name(&name).unwrap().read_to_end(&mut ba).unwrap();
        let mut bb = Vec::new();
        zb.by_name(&name).unwrap().read_to_end(&mut bb).unwrap();
        assert_eq!(ba, bb, "{name} 字节一致");
    }
    assert_eq!(rep_checked.written, units.len(), "全部单元写入（含格）");
    assert!(rep_checked.skipped.is_empty(), "一致源不产生跳过");
    assert_eq!(rep_plain.written, rep_checked.written);
    assert_eq!(rep_plain.skipped, rep_checked.skipped);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 源校验失败路径：段落与表格格各一例——该单元跳过（报告记 id 与
/// 原因）、该处原文保留；一致单元照常写入（部分命中计数）。
#[test]
fn source_mismatch_skips_para_and_cell_keeps_original() {
    let dir = case_dir("src-bad");
    let in_path = build_epub_parts(&dir, &[CH3]);
    let out_path = dir.join("out.epub");
    let units = to_translation_units(&parse_doc(&in_path));
    // 坏源目标按**文本**锁定（段落「如下表所示。」+ 格「电压」）——
    // 块序/单元数随 fixture 演进，id 动态推导而非硬编码
    let bad_para_id = units
        .iter()
        .find(|u| u.text == "如下表所示。")
        .expect("fixture 含该段落单元")
        .id
        .clone();
    let bad_cell_id = units
        .iter()
        .find(|u| u.text == "电压")
        .expect("fixture 含该格单元")
        .id
        .clone();
    assert!(units.len() >= 3, "至少：坏段 + 坏格 + 一致格");

    let bad = [bad_para_id.as_str(), bad_cell_id.as_str()];
    let pairs: Vec<crate::emit::TranslationPair> = units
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
    let report = writeback_epub(&in_path, &pairs, BiStrategy::TranslationOnly, &out_path).unwrap();

    assert_eq!(report.written, units.len() - 2, "其余单元全部写入（含格）");
    assert_eq!(
        report.skipped,
        [
            (
                bad_para_id.clone(),
                "源文本不一致（提取后文件已变更）".to_string()
            ),
            (
                bad_cell_id.clone(),
                "源文本不一致（提取后文件已变更）".to_string()
            ),
        ],
        "跳过按文档序记 id 与原因"
    );

    // 跳过单元该处原文保留；一致单元照常替换
    let raw = EpubRawBackend::default().parse(&out_path).unwrap();
    let ch3 = &raw.pages[0].items[0].text;
    assert!(ch3.contains("<p>如下表所示。</p>"), "坏源段落原样：{ch3}");
    assert!(ch3.contains("<td>电压</td>"), "坏源格原样：{ch3}");
    assert!(ch3.contains("<th>译·名称</th>"), "一致格照常写入：{ch3}");

    let _ = std::fs::remove_dir_all(&dir);
}
