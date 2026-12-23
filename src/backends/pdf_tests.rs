use super::*;
use std::path::PathBuf;
use crate::model::BlockSource;

/// 样例输出统一放 target/ 下，目录随进程隔离避免并行互踩。
fn probe_dir(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("pdf-m1-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 渲染用例兼容锁（hayro 纯 Rust 进程内光栅化后已不依赖外部 pdftoppm/PATH）。
static PATH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 纯 Rust `hayro` 进程内渲染恒可用，无需外部 `pdftoppm` / `ghostscript`。
fn prepare_renderer() -> std::result::Result<Option<PathBuf>, &'static str> {
    Ok(None)
}

/// 回归：assemble 曾漏赋 Page.blocks（M4 DjVu 工人发现），Document 层
/// 必须携带块（emit/翻译单元/RAG 全都消费 blocks）。
#[test]
fn assembled_document_has_blocks() {
    let raw = crate::plugin::RawDoc {
        pages: vec![crate::plugin::RawPage {
            name: Some("1".into()),
            items: vec![
                crate::plugin::RawTextItem {
                    text: "第一行".into(),
                    bbox: Some(crate::model::Rect { x0: 1.0, y0: 1.0, x1: 9.0, y1: 5.0 }),
                    source: crate::model::BlockSource::TextLayer,
                    ..Default::default()
                },
            ],
            coord_units: Some(crate::model::CoordUnits::Pt),
            ..Default::default()
        }],
        ..Default::default()
    };
    let doc = PdfPlugin.assemble(&raw);
    assert_eq!(doc.pages[0].blocks.len(), 1);
    assert_eq!(doc.pages[0].blocks[0].content, "第一行");
    assert_eq!(doc.pages[0].blocks[0].source, crate::model::BlockSource::TextLayer);
    assert_eq!(doc.pages[0].text, "第一行");
}

/// 回归：assemble 必须把 item.meta 透传为 Block.meta（office 系透传，
/// pdf 曾漏——running-detect 的 running/region 标记进 IR 全靠它）。
#[test]
fn assemble_passes_item_meta_to_block() {
    let mut meta = std::collections::BTreeMap::new();
    meta.insert("running".to_string(), crate::model::MetaValue::Bool(true));
    meta.insert("region".to_string(), crate::model::MetaValue::Str("header".into()));
    let raw = RawDoc {
        pages: vec![RawPage {
            name: Some("1".into()),
            items: vec![RawTextItem {
                text: "页眉文本".into(),
                bbox: Some(Rect { x0: 60.0, y0: 780.0, x1: 400.0, y1: 800.0 }),
                source: BlockSource::TextLayer,
                meta,
                ..Default::default()
            }],
            coord_units: Some(CoordUnits::Pt),
            ..Default::default()
        }],
        ..Default::default()
    };
    let doc = PdfPlugin.assemble(&raw);
    let b = &doc.pages[0].blocks[0];
    assert_eq!(b.meta.get("running"), Some(&crate::model::MetaValue::Bool(true)));
    assert_eq!(
        b.meta.get("region"),
        Some(&crate::model::MetaValue::Str("header".into()))
    );
}

/// 端到端（oxidize-pdf 构造 5 页文字层件）：每页同位页眉 + 页脚
/// 「第 N 页」（数字归一命中）+ 各页唯一正文，走 engine 全管线
///（parse 链 → 处理链 running-detect → assemble 透传 → 翻译单元），
/// 断言页眉/页脚块与单元的 running 标志、正文不受影响。
#[test]
fn running_detect_end_to_end_via_engine() {
    const BODIES: [&str; 5] = [
        "深秋的校园格外安静，银杏叶铺满了整条林荫道。",
        "图书馆的阅览室里，学生们埋头写着各自的报告。",
        "会议室的灯一直亮到深夜，方案改到第七稿才定。",
        "他推开门，把打印好的文件放在桌上就走了。",
        "晨雾漫过山谷时，早班的列车正驶出站台。",
    ];
    let dir = probe_dir("running");
    let pdf = dir.join("running.pdf");
    let Some((mut oxd, _)) = sample::doc_with_cjk_font() else {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    };
    for (i, body) in BODIES.iter().enumerate() {
        let mut page = oxidize_pdf::Page::a4();
        let ctx = page.text();
        // 页眉（视觉页顶；Pt 空间 y 向上 → 大 y 值）/ 正文（各页唯一）/
        // 页脚（视觉页底，页码变体）
        for (y, line) in [
            (790.0, "docforge running 样例文档".to_string()),
            (700.0, (*body).to_string()),
            (50.0, format!("第 {} 页", i + 1)),
        ] {
            let _ = ctx
                .set_font(oxidize_pdf::text::Font::Custom("CJK".into()), 12.0)
                .at(60.0, y)
                .write(&line);
        }
        oxd.add_page(page);
    }
    oxd.save(&pdf).expect("样例 PDF 写出失败");

    // engine 全管线：文本族注册（含 running-detect）+ pdf 后端
    let mut reg = crate::registry::Registry::new();
    crate::plugins::text::register_defaults(&mut reg);
    register(&mut reg, PdfOptions::default());
    let doc = crate::DocumentEngine::new(reg).parse(&pdf).expect("engine 解析失败");
    assert_eq!(doc.pages.len(), 5);

    let mut header_texts: Vec<&str> = Vec::new();
    for (p_idx, page) in doc.pages.iter().enumerate() {
        assert_eq!(page.blocks.len(), 3, "第 {} 页应为 3 行", p_idx + 1);
        // 文字层页无页尺寸（pdf-inspector 不暴露页框）→ raw 坐标键口径：
        // 页眉/页脚标 running、无位置带；正文不标。行序 = 提取序（自上而下）。
        let b = &page.blocks;
        assert_eq!(b[0].content, "docforge running 样例文档", "第 {} 页页眉", p_idx + 1);
        assert_eq!(
            b[0].meta.get("running"),
            Some(&crate::model::MetaValue::Bool(true)),
            "第 {} 页页眉标 running",
            p_idx + 1
        );
        assert!(!b[0].meta.contains_key("region"), "文字层页无页高：不带位置带");
        assert_eq!(b[1].content, BODIES[p_idx], "第 {} 页正文", p_idx + 1);
        assert!(!b[1].meta.contains_key("running"), "正文块不标");
        assert_eq!(b[2].content, format!("第 {} 页", p_idx + 1), "第 {} 页页脚", p_idx + 1);
        assert_eq!(
            b[2].meta.get("running"),
            Some(&crate::model::MetaValue::Bool(true)),
            "第 {} 页页脚标 running（数字归一命中）",
            p_idx + 1
        );
        assert!(!b[2].meta.contains_key("region"));
        header_texts.push(b[0].content.as_str());
    }
    assert!(
        header_texts.windows(2).all(|w| w[0] == w[1]),
        "五页页眉文本一致（同键分组的前提）"
    );

    // 单元层：每页页眉/页脚单元 running=true（共 10），正文单元 false
    let units = crate::emit::to_translation_units(&doc);
    assert_eq!(units.len(), 15, "3 行 × 5 页全进翻译流");
    assert_eq!(units.iter().filter(|u| u.running).count(), 10, "页眉+页脚单元标 running");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 归一化编辑距离相似度。
fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let max = a.len().max(b.len());
    if max == 0 {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - (prev[b.len()] as f64) / (max as f64)
}

#[test]
fn text_layer_pdf_routes_all_pages_to_textlayer() {
    let dir = probe_dir("text");
    let pdf = dir.join("sample.pdf");
    let Some(font) = sample::generate_text_pdf(&pdf) else {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    };

    let raw = parse_pdf(&pdf, &PdfOptions::default()).expect("路由失败");
    assert_eq!(raw.pages.len(), 2, "两页全是文字层（字体：{font}）");

    for (i, rp) in raw.pages.iter().enumerate() {
        assert!(!rp.items.is_empty(), "第 {} 页提取为空", i + 1);
        assert_eq!(rp.coord_units, Some(CoordUnits::Pt));
        for exp in sample::SAMPLE_PAGES[i] {
            let best = rp
                .items
                .iter()
                .map(|it| similarity(exp, &it.text))
                .fold(0.0f64, f64::max);
            assert!(
                best >= 0.98,
                "第 {} 页期望行 {exp:?} 最相似度 {best:.3} < 0.98，实际行集：{:?}",
                i + 1,
                rp.items.iter().map(|it| &it.text).collect::<Vec<_>>()
            );
        }
        for it in &rp.items {
            assert_eq!(it.source, BlockSource::TextLayer);
            assert!(it.confidence.is_none(), "文字层行不带置信度");
            assert!(it.quad.is_none(), "文字层行不带四点框");
            let Some(b) = it.bbox else { panic!("文字层行应有 bbox") };
            assert!(b.x0 <= b.x1 && b.y0 <= b.y1, "bbox 自洽：{b:?}");
            assert!(b.x0 > 0.0 && b.y1 > 0.0, "PDF 点空间坐标应为正：{b:?}");
        }
    }
    assert!(!raw.needs_ocr, "纯文字层件不应标记 needs_ocr");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mixed_pdf_auto_without_engine_reports_unsupported() {
    let dir = probe_dir("auto-noeng");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let err = parse_pdf(&pdf, &PdfOptions::default()).expect_err("无引擎应报错");
    assert_eq!(err.code, ErrorCode::Unsupported, "实际：{err:?}");
    assert!(err.message.contains("需 OCR 引擎"), "实际：{}", err.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mixed_pdf_off_mode_skips_scan_pages() {
    let dir = probe_dir("off");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions { mode: OcrMode::Off, ..Default::default() };
    let raw = parse_pdf(&pdf, &opts).expect("Off 模式不应失败");
    assert_eq!(raw.pages.len(), 2);
    assert!(!raw.pages[0].items.is_empty(), "页 1 文字层正常提取");
    assert!(raw.pages[1].items.is_empty(), "页 2 扫描页不出块");
    assert_eq!(raw.pages[0].coord_units, Some(CoordUnits::Pt));
    assert!(raw.needs_ocr, "扫描页被跳过应标记 needs_ocr");
    let w = raw.meta.get("warnings").expect("应有告警");
    assert!(w.contains("第 2 页") && w.contains("未 OCR"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn on_mode_requires_engine_for_all_pages() {
    let dir = probe_dir("on-noeng");
    let pdf = dir.join("sample.pdf");
    if sample::generate_text_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions { mode: OcrMode::On, ..Default::default() };
    let err = parse_pdf(&pdf, &opts).expect_err("On 模式无引擎应报错");
    assert!(err.message.contains("需 OCR 引擎"), "实际：{}", err.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_file_error_is_unsupported() {
    let err = parse_pdf(
        Path::new("/nonexistent/docforge/definitely-missing.pdf"),
        &PdfOptions::default(),
    )
    .expect_err("缺文件应报错");
    assert_eq!(err.code, ErrorCode::Unsupported);
    assert!(err.message.contains("文件不存在"), "实际：{}", err.message);
}

/// 损坏 PDF 送 `hayro` 渲染应返回 `ErrorCode::Corrupt` 而非 panic。
#[test]
fn hayro_renders_corrupt_pdf_with_corrupt_error() {
    let dir = probe_dir("corrupt-hayro");
    let bad_pdf = dir.join("bad.pdf");
    std::fs::write(&bad_pdf, b"%PDF-1.7\nnot a valid pdf body").unwrap();
    let err = render_pages(&bad_pdf, 1, 1, 150).expect_err("损坏 PDF 渲染应报错");
    assert_eq!(err.code, ErrorCode::Corrupt);
    assert!(err.message.contains("hayro"), "实际：{}", err.message);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 页内分治 Mock 引擎：无视裁剪图内容，固定返回 2 行（crop 局部像素
/// 坐标、左上原点），校验坐标换算与 Ocr 语义透传（形态对齐 ocr/images.rs
/// 的 MockEngine）。
struct MockRegionEngine;
impl crate::ocr::OcrEngine for MockRegionEngine {
    fn name(&self) -> &str {
        "mock-region"
    }
    fn recognize(
        &self,
        _image: &image::RgbaImage,
    ) -> std::result::Result<Vec<crate::ocr::RecognizedLine>, String> {
        Ok(vec![
            crate::ocr::RecognizedLine {
                text: "图区识别行一".into(),
                score: 0.9,
                quad: [[100.0, 120.0], [500.0, 120.0], [500.0, 160.0], [100.0, 160.0]],
            },
            crate::ocr::RecognizedLine {
                text: "图区识别行二".into(),
                score: 0.8,
                quad: [[100.0, 300.0], [420.0, 300.0], [420.0, 340.0], [100.0, 340.0]],
            },
        ])
    }
}

/// 页内分治端到端：intra_page=true + Mock 引擎 → 页 1 同时有文字层行与
/// Ocr 行，coord_units 统一 Pt，OCR 行 bbox 落在图区 pt 范围（±30pt）内。
/// 需渲染：有真 pdftoppm 用真的，否则 gs shim 顶替（prepare_renderer）。
#[test]
fn intra_page_split_ocr_fills_image_region() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let shim = match prepare_renderer() {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("skip：{msg}");
            return;
        }
    };
    let dir = probe_dir("intra-ocr");
    let pdf = dir.join("intra.pdf");
    if sample::generate_intra_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions {
        intra_page: true,
        engine: Some(std::sync::Arc::new(MockRegionEngine)),
        ..Default::default()
    };
    // shim 目录前插 PATH（PATH_LOCK 保证与 PATH 操纵用例互斥），跑完还原
    let old = std::env::var_os("PATH");
    if let Some(d) = &shim {
        let new = match old.as_ref() {
            Some(p) => format!("{}:{}", d.display(), p.to_string_lossy()),
            None => d.display().to_string(),
        };
        std::env::set_var("PATH", new);
    }
    let result = parse_pdf(&pdf, &opts);
    match old {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    let raw = result.expect("页内分治解析失败");
    assert_eq!(raw.pages.len(), 1);
    let page = &raw.pages[0];
    assert_eq!(page.coord_units, Some(CoordUnits::Pt), "混合页统一 Pt");
    let text_rows = page
        .items
        .iter()
        .filter(|i| i.source == BlockSource::TextLayer)
        .count();
    assert!(text_rows >= 3, "文字层行数 {text_rows} < 3，分治前置不成立");
    let ocr: Vec<_> = page
        .items
        .iter()
        .filter(|i| i.source == BlockSource::Ocr)
        .collect();
    assert_eq!(
        ocr.len(),
        2,
        "实际行集：{:?}",
        page.items.iter().map(|i| (&i.source, &i.text)).collect::<Vec<_>>()
    );
    for it in &ocr {
        assert!(it.confidence.unwrap_or(0.0) > 0.0, "OCR 行应带正置信度");
        assert!(it.quad.is_none(), "混合页 OCR 行不出 quad（裁剪局部系，见 crop_and_ocr_region）");
        let b = it.bbox.expect("OCR 行应有 bbox");
        // 图区 pt：x 40–460、y 40–340，±30pt 容差粗断言
        assert!(b.x0 > 10.0 && b.x1 < 490.0, "OCR 行 x 越出图区±30pt：{b:?}");
        assert!(b.y0 > 10.0 && b.y1 < 370.0, "OCR 行 y 越出图区±30pt：{b:?}");
    }
    // 阅读序合并：整页 y1 非升序（文字层在上、两行 OCR 在图区）
    let bboxes: Vec<_> = page.items.iter().filter_map(|i| i.bbox).collect();
    for w in bboxes.windows(2) {
        assert!(w[0].y1 >= w[1].y1, "阅读序破坏：{bboxes:?}");
    }
    // 混合分治页顺手填页面 pt 尺寸（A4 ≈ 595×842，渲染反推）
    let (w, h) = (page.width.unwrap_or(0.0), page.height.unwrap_or(0.0));
    assert!(w > 560.0 && w < 630.0 && h > 810.0 && h < 870.0, "页面尺寸异常：{w}×{h}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// intra_page 缺省（false）与现状等价：同一件纯直提，无 Ocr 行。
#[test]
fn intra_page_off_by_default_equivalent() {
    let dir = probe_dir("intra-off");
    let pdf = dir.join("intra.pdf");
    if sample::generate_intra_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let raw = parse_pdf(&pdf, &PdfOptions::default()).expect("默认解析失败");
    assert_eq!(raw.pages.len(), 1);
    assert!(!raw.pages[0].items.is_empty(), "文字层直提不应为空");
    assert!(
        raw.pages[0].items.iter().all(|i| i.source == BlockSource::TextLayer),
        "默认不开 intra_page 不应出现 Ocr 行"
    );
    assert_eq!(raw.pages[0].coord_units, Some(CoordUnits::Pt));
    let _ = std::fs::remove_dir_all(&dir);
}

/// intra_page 开 + 无引擎：判定为真也不失败，纯直提 + 一条"未 OCR"告警。
#[test]
fn intra_page_no_engine_warns_not_fails() {
    let dir = probe_dir("intra-noeng");
    let pdf = dir.join("intra.pdf");
    if sample::generate_intra_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions { intra_page: true, ..Default::default() };
    let raw = parse_pdf(&pdf, &opts).expect("无引擎不应失败");
    assert!(!raw.pages[0].items.is_empty(), "纯直提不应为空");
    assert!(
        raw.pages[0].items.iter().all(|i| i.source == BlockSource::TextLayer),
        "无引擎不应出现 Ocr 行"
    );
    let w = raw.meta.get("warnings").expect("应有告警");
    assert!(w.contains("未 OCR") && w.contains("无引擎"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 页级进度回调：2 页件按页序逐页回调 (1,2)(2,2)（文字层件无渲染依赖，
/// 回调点 = 各页组装完成点，计数单调）。
#[test]
fn progress_callback_counts_all_pages() {
    let dir = probe_dir("progress");
    let pdf = dir.join("sample.pdf");
    if sample::generate_text_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let calls: std::sync::Arc<std::sync::Mutex<Vec<(u32, u32)>>> = std::sync::Arc::default();
    let cb_calls = calls.clone();
    let opts = PdfOptions {
        on_progress: Some(std::sync::Arc::new(move |done, total| {
            cb_calls.lock().unwrap().push((done, total));
            true
        })),
        ..Default::default()
    };
    let raw = parse_pdf(&pdf, &opts).expect("解析失败");
    assert_eq!(raw.pages.len(), 2);
    assert_eq!(*calls.lock().unwrap(), [(1, 2), (2, 2)], "回调序 = 页序");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 进度回调取消：页 1 完成后返回 false → Ok 返回（不是 Err）、页 1 保留
/// 块、页 2 出空占位（页号对齐）、warnings 含中止标记。
#[test]
fn progress_cancel_keeps_done_pages() {
    let dir = probe_dir("cancel");
    let pdf = dir.join("sample.pdf");
    if sample::generate_text_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions {
        on_progress: Some(std::sync::Arc::new(|done, _total| done < 1)),
        ..Default::default()
    };
    let raw = parse_pdf(&pdf, &opts).expect("中止是 Ok 语义，不应报错");
    assert_eq!(raw.pages.len(), 2, "空占位保持页号对齐");
    assert!(!raw.pages[0].items.is_empty(), "已完成的页 1 保留块");
    assert!(raw.pages[1].items.is_empty(), "页 2 未处理，出空占位");
    assert_eq!(raw.pages[1].name.as_deref(), Some("2"));
    let w = raw.meta.get("warnings").expect("应有中止告警");
    assert!(w.contains("用户中止于第 1 页"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 计数 Mock 引擎：AtomicUsize 记录 recognize 调用次数，断言取消后
/// "算力截停"（不止产出截停）。固定返回一行，使 OCR 产出可断言。
struct CountingEngine {
    calls: std::sync::atomic::AtomicUsize,
}

impl CountingEngine {
    fn new() -> Self {
        Self { calls: std::sync::atomic::AtomicUsize::new(0) }
    }
    fn count(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl crate::ocr::OcrEngine for CountingEngine {
    fn name(&self) -> &str {
        "counting"
    }
    fn recognize(
        &self,
        _image: &image::RgbaImage,
    ) -> std::result::Result<Vec<crate::ocr::RecognizedLine>, String> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(vec![crate::ocr::RecognizedLine {
            text: "计数引擎识别行".into(),
            score: 0.9,
            quad: [[0.0, 0.0], [100.0, 0.0], [100.0, 20.0], [0.0, 20.0]],
        }])
    }
}

/// 取消先于扫描页（懒式管线核心断言）：混合件（页 1 文字层 + 页 2 扫描）
/// 页 1 回调即 false → Ok 返回、页 2 空占位，且 Mock 引擎 recognize 调用
/// 次数 == 0——取消截停产出，也截停算力（页 2 的区间渲染与 OCR 整段
/// 不发生）。页 1 为文字层页，全程无渲染依赖。
#[test]
fn cancel_before_scan_pages_skips_ocr_entirely() {
    let dir = probe_dir("cancel-noocr");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let engine = std::sync::Arc::new(CountingEngine::new());
    let opts = PdfOptions {
        mode: OcrMode::Auto,
        engine: Some(engine.clone()),
        on_progress: Some(std::sync::Arc::new(|_done, _total| false)),
        ..Default::default()
    };
    let raw = parse_pdf(&pdf, &opts).expect("取消是 Ok 语义，不应报错");
    assert_eq!(engine.count(), 0, "核心断言：取消后扫描页完全没进 OCR 引擎");
    assert_eq!(raw.pages.len(), 2, "空占位保持页号对齐");
    assert!(!raw.pages[0].items.is_empty(), "已产出的页 1 文字层保留");
    assert!(raw.pages[1].items.is_empty(), "页 2 未处理，出空占位");
    assert_eq!(raw.pages[1].name.as_deref(), Some("2"));
    let w = raw.meta.get("warnings").expect("应有中止告警");
    assert!(w.contains("用户中止于第 1 页"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 取消截停区间内余页 OCR：两扫描页件（On 模式全页 raster，区间 [1,2]
/// 渲染一次完成）页 1 OCR + 回调 false → 页 2 不再进引擎（recognize 恰好
/// 1 次），页 2 空占位。渲染依赖同 intra 用例（真 pdftoppm 或 gs shim
/// 顶替；区间自页 1 起，shim 的 %d 序号与页码重合）。
#[test]
fn cancel_midway_stops_remaining_ocr() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let shim = match prepare_renderer() {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("skip：{msg}");
            return;
        }
    };
    let dir = probe_dir("cancel-mid");
    let pdf = dir.join("sample.pdf");
    if sample::generate_text_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let engine = std::sync::Arc::new(CountingEngine::new());
    let opts = PdfOptions {
        mode: OcrMode::On,
        engine: Some(engine.clone()),
        on_progress: Some(std::sync::Arc::new(|done, _total| done < 1)),
        ..Default::default()
    };
    // shim 目录前插 PATH（PATH_LOCK 保证与 PATH 操纵用例互斥），跑完还原
    let old = std::env::var_os("PATH");
    if let Some(d) = &shim {
        let new = match old.as_ref() {
            Some(p) => format!("{}:{}", d.display(), p.to_string_lossy()),
            None => d.display().to_string(),
        };
        std::env::set_var("PATH", new);
    }
    let result = parse_pdf(&pdf, &opts);
    match old {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    let raw = result.expect("取消是 Ok 语义，不应报错");
    assert_eq!(engine.count(), 1, "区间内逐页截停：页 2 不再进 OCR 引擎");
    assert_eq!(raw.pages.len(), 2);
    assert!(!raw.pages[0].items.is_empty(), "页 1 OCR 已产出保留");
    assert_eq!(
        raw.pages[0].coord_units,
        Some(CoordUnits::Px { dpi: DEFAULT_DPI as f32 }),
        "On 模式页 1 走渲染+OCR 坐标系"
    );
    assert!(raw.pages[1].items.is_empty(), "页 2 未 OCR，空占位");
    assert_eq!(raw.pages[1].name.as_deref(), Some("2"));
    let w = raw.meta.get("warnings").expect("应有中止告警");
    assert!(w.contains("用户中止于第 1 页"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// keep_raster_pages：扫描页渲染图以 PNG 进 Page.images（assemble 透传），
/// 与 OCR 消费同一渲染图；默认关闭时 images 为空。渲染依赖同 intra 用例
///（真 pdftoppm 或 gs shim 顶替）；顺带断言扫描页 OCR 行 quad 直通
///（RawTextItem → assemble → Block.quad 全程保留）。
#[test]
fn keep_raster_pages_attaches_png() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let shim = match prepare_renderer() {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("skip：{msg}");
            return;
        }
    };
    let dir = probe_dir("keep-raster");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let mk_opts = |keep: bool| PdfOptions {
        engine: Some(std::sync::Arc::new(MockRegionEngine)),
        keep_raster_pages: keep,
        ..Default::default()
    };
    // shim 目录前插 PATH（PATH_LOCK 保证与 PATH 操纵用例互斥），两轮解析
    //（开/关）跑完统一还原
    let old = std::env::var_os("PATH");
    if let Some(d) = &shim {
        let new = match old.as_ref() {
            Some(p) => format!("{}:{}", d.display(), p.to_string_lossy()),
            None => d.display().to_string(),
        };
        std::env::set_var("PATH", new);
    }
    let on = parse_pdf(&pdf, &mk_opts(true));
    let off = parse_pdf(&pdf, &mk_opts(false));
    match old {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    let on = on.expect("开启解析失败");
    let off = off.expect("关闭解析失败");

    // RawPage 层：渲染页图 ext="png"、px 记录渲染尺寸；OCR 行 quad 直通
    let raw_page = &on.pages[1];
    assert_eq!(raw_page.images.len(), 1, "扫描页恰一张渲染页图");
    let raw_im = &raw_page.images[0];
    assert_eq!(raw_im.ext, "png");
    let (pw, ph) = raw_im.px.expect("渲染页图应带像素尺寸");
    assert!(pw > 0 && ph > 0);
    assert!(
        raw_page.items.iter().all(|i| i.quad.is_some()),
        "扫描页 OCR 行四点框直通"
    );
    assert!(on.pages[0].images.is_empty(), "文字层页不产渲染页图");

    // IR 层：assemble 透传 → Page.images[0] 为 PNG（magic 头）
    let doc = PdfPlugin.assemble(&on);
    assert!(doc.pages[0].images.is_empty());
    assert_eq!(doc.pages[1].images.len(), 1);
    let im = &doc.pages[1].images[0];
    assert!(!im.data.is_empty(), "渲染页字节非空");
    assert!(
        im.data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "应为 PNG 头"
    );
    assert_eq!(im.bbox, None, "整页渲染图无定位框");
    // OCR 行 quad 经 assemble 透传至 Block.quad
    let ocr_block = doc.pages[1]
        .blocks
        .iter()
        .find(|b| b.source == BlockSource::Ocr)
        .expect("应有 Ocr 块");
    assert_eq!(
        ocr_block.quad,
        Some([[100.0, 120.0], [500.0, 120.0], [500.0, 160.0], [100.0, 160.0]]),
        "MockRegionEngine 首行四点框原样保留"
    );

    // 关：默认不保留渲染页图
    let doc_off = PdfPlugin.assemble(&off);
    assert!(doc_off.pages[1].images.is_empty(), "默认不保留渲染页图");
    let _ = std::fs::remove_dir_all(&dir);
}

/// needs_intra_page_split 判定单测：大图+少文字→false（防越权）；
/// 大图+文字够+无覆盖→true；小图/扁条→false；文字覆盖图 30%+→false。
fn img_item(x: f32, y: f32, w: f32, h: f32) -> pdf_inspector::TextItem {
    pdf_inspector::TextItem {
        text: "[Image: t]".into(),
        x,
        y,
        width: w,
        height: h,
        font: String::new(),
        font_tag: String::new(),
        legacy_symbol_rewrite: false,
        font_size: 0.0,
        page: 1,
        is_bold: false,
        is_italic: false,
        font_weight: None,
        bold_source: None,
        fixed_pitch: None,
        fill_color: None,
        stroke_color: None,
        render_mode: None,
        is_underline: false,
        is_strikeout: false,
        rotation: 0.0,
        advance_known: true,
        item_type: ItemType::Image,
        mcid: None,
        baseline_shift: 0.0,
    }
}

fn text_line(x0: f32, y0: f32, x1: f32, y1: f32) -> RawTextItem {
    RawTextItem {
        text: "行".into(),
        bbox: Some(Rect { x0, y0, x1, y1 }),
        source: BlockSource::TextLayer,
        ..Default::default()
    }
}

#[test]
fn needs_intra_page_split_unit() {
    // 大图：400×300 = 120_000 pt² ≥ 96_000，高 300 ≥ 60
    let big = img_item(60.0, 40.0, 400.0, 300.0);
    // 文字够：3 行，全在图外（上半页）
    let lines = [
        text_line(0.0, 600.0, 500.0, 614.0),
        text_line(0.0, 620.0, 500.0, 634.0),
        text_line(0.0, 640.0, 500.0, 654.0),
    ];
    // 大图 + 少文字 → false（文字太少的页归页级路由管，防越权）
    assert!(!needs_intra_page_split(&lines[..2], std::slice::from_ref(&big)));
    // 大图 + 文字够 + 无覆盖 → true
    assert!(needs_intra_page_split(&lines, std::slice::from_ref(&big)));
    // 小图（面积不足）→ false
    let small = img_item(60.0, 40.0, 100.0, 40.0);
    assert!(!needs_intra_page_split(&lines, std::slice::from_ref(&small)));
    // 扁宽装饰条：面积够（100_000 pt²）但高 < 60 → false
    let strip = img_item(0.0, 40.0, 2000.0, 50.0);
    assert!(!needs_intra_page_split(&lines, &[strip]));
    // 文字行覆盖图 41%（>30%）→ false（文字层已覆盖，防双份）
    // 覆盖行 (70,50)-(450,180)：重叠 380×130 = 49_400 / 120_000 ≈ 41%
    let cover = [text_line(70.0, 50.0, 450.0, 180.0), lines[1].clone(), lines[2].clone()];
    assert!(!needs_intra_page_split(&cover, &[big]));
}

/// 裁剪探针引擎：把拿到的裁剪图尺寸作为"识别文本"返回，并把行画在
/// 裁剪图 (0,0)-(10,10)——借以精确校验 pt→px 裁剪矩形与 px→pt 翻转换算。
struct CropProbeEngine;
impl crate::ocr::OcrEngine for CropProbeEngine {
    fn name(&self) -> &str {
        "crop-probe"
    }
    fn recognize(
        &self,
        image: &image::RgbaImage,
    ) -> std::result::Result<Vec<crate::ocr::RecognizedLine>, String> {
        Ok(vec![crate::ocr::RecognizedLine {
            text: format!("{}x{}", image.width(), image.height()),
            score: 0.9,
            quad: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
        }])
    }
}

/// crop_and_ocr_region 坐标换算单测（无渲染依赖）：A4@200dpi 整页图
/// 1654×2339，图区 pt (60,40)-(460,340) → 裁剪 px x 166→1278、y 1394→2228
/// （1112×834）；探针行（裁剪图左上 10×10）→ 整页 pt x ≈59.76–63.36、
/// y ≈336.6–340.2（上缘贴图区上缘 340，y 已翻转）。
#[test]
fn crop_and_ocr_region_maps_coords() {
    let page = image::RgbaImage::new(1654, 2339);
    let h_pt = 2339.0 * 72.0 / 200.0; // 842.04，与渲染反推一致
    let rect = Rect { x0: 60.0, y0: 40.0, x1: 460.0, y1: 340.0 };
    let items = crop_and_ocr_region(&page, rect, 200, h_pt, &CropProbeEngine).unwrap();
    assert_eq!(items.len(), 1);
    // 裁剪矩形推导：x 166..1278、y 1394..2228
    assert_eq!(items[0].text, "1112x834", "裁剪 px 尺寸不符");
    // 翻转换算：探针行贴裁剪图左上 → 整页 pt 贴图区左上（60,340）
    let b = items[0].bbox.expect("OCR 行应有 bbox");
    assert!((b.x0 - 59.76).abs() < 1.5, "x0 实际 {}", b.x0);
    assert!((b.x1 - 63.36).abs() < 1.5, "x1 实际 {}", b.x1);
    assert!((b.y0 - 336.6).abs() < 1.5, "y0 实际 {}", b.y0);
    assert!((b.y1 - 340.2).abs() < 1.5, "y1 实际 {}（应≈图区上缘 340）", b.y1);
    assert!(b.y0 < b.y1, "翻转后 y 语义应保持 y0=下缘 < y1=上缘");
}

/// 阅读序合并单测：y1 降序（页面上方在前），同 y 按 x0 升序。
#[test]
fn merge_by_reading_order_sorts_y_desc_x_asc() {
    let top = text_line(100.0, 700.0, 200.0, 714.0);
    let low_left = text_line(10.0, 300.0, 90.0, 314.0);
    let low_right = text_line(300.0, 300.0, 380.0, 314.0);
    let merged =
        merge_by_reading_order(vec![top.clone()], vec![low_right.clone(), low_left.clone()]);
    assert_eq!(merged[0].bbox, top.bbox, "y1 大的行在前");
    assert_eq!(merged[1].bbox, low_left.bbox, "同 y 按 x0 升序");
    assert_eq!(merged[2].bbox, low_right.bbox);
}

/// 混合件 Auto + oar 引擎端到端：`cargo test --features ocr-oar -- --ignored`。
/// 需要本机 pdftoppm 与 ~/.oar 模型缓存（首次运行自动下载）。
#[test]
#[cfg(feature = "ocr-oar")]
#[ignore = "需要 oar-ocr 模型与系统 pdftoppm"]
fn mixed_pdf_auto_ocr_end_to_end() {
    let dir = probe_dir("ocr-e2e");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions {
        engine: Some(crate::ocr::oar::OarOcrEngine::shared()),
        ..Default::default()
    };
    let raw = parse_pdf(&pdf, &opts).expect("端到端失败");
    assert_eq!(raw.pages.len(), 2);
    // 页 1：文字层
    assert_eq!(raw.pages[0].coord_units, Some(CoordUnits::Pt));
    assert!(raw.pages[0].items.iter().all(|i| i.source == BlockSource::TextLayer));
    // 页 2：OCR（条带是纯色块，识别行可能为空——至少坐标/来源语义正确）
    assert_eq!(
        raw.pages[1].coord_units,
        Some(CoordUnits::Px { dpi: DEFAULT_DPI as f32 })
    );
    for it in &raw.pages[1].items {
        assert_eq!(it.source, BlockSource::Ocr);
        assert!(it.confidence.unwrap_or(0.0) > 0.0, "OCR 行应带正置信度");
    }
    println!("页 2 OCR 行数：{}", raw.pages[1].items.len());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 等价性金测（核心）：混合件（页 1 文字层 + 页 2 扫描页，Mock 引擎）
/// 分别走批式 parse_pdf→assemble→finalize 与深度流式 parse_streaming
///（收集），断言逐页相等（PartialEq 全字段）与 meta 统计一致——
/// produce_page 抽取 + 流式入口是行为等价重构。
#[test]
fn pdf_streaming_equals_batch() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let shim = match prepare_renderer() {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("skip：{msg}");
            return;
        }
    };
    let dir = probe_dir("stream-eq");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions {
        engine: Some(std::sync::Arc::new(MockRegionEngine)),
        ..Default::default()
    };
    // shim 目录前插 PATH（PATH_LOCK 保证与 PATH 操纵用例互斥），两轮解析
    //（批式/流式）跑完统一还原
    let old = std::env::var_os("PATH");
    if let Some(d) = &shim {
        let new = match old.as_ref() {
            Some(p) => format!("{}:{}", d.display(), p.to_string_lossy()),
            None => d.display().to_string(),
        };
        std::env::set_var("PATH", new);
    }
    let batch = parse_pdf(&pdf, &opts);
    let mut collected: Vec<Page> = Vec::new();
    let stream = parse_streaming(&pdf, &opts, &mut |page: Page| {
        collected.push(page);
        true
    });
    match old {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    // engine 组装段会回填 file_type（流式入口自述 "pdf"，同一语义位），
    // 批式基线补齐同值再比
    let mut batch_doc = PdfPlugin.assemble(&batch.expect("批式解析失败")).finalize();
    batch_doc.meta.file_type = "pdf".to_string();
    let stream_meta = stream.expect("流式解析失败");

    // 逐页相等（Debug/PartialEq 全字段：blocks/text/images/coord_units/name）
    assert_eq!(
        collected.len(),
        batch_doc.pages.len(),
        "投递页数 = 批式页数"
    );
    for (i, (sp, bp)) in collected.iter().zip(batch_doc.pages.iter()).enumerate() {
        assert_eq!(sp, bp, "第 {} 页流式与批式不相等", i + 1);
    }
    // meta 统计一致（file_type/page_count/text_length/image_count/extra）
    assert_eq!(stream_meta, batch_doc.meta, "meta 统计一致");
    // 抽查路由语义（等价性不掩盖页级路由正确性）：页 1 文字层 Pt、
    // 页 2 扫描页 OCR Px 且有 Mock 识别块
    assert_eq!(collected[0].coord_units, Some(CoordUnits::Pt));
    assert_eq!(
        collected[1].coord_units,
        Some(CoordUnits::Px { dpi: DEFAULT_DPI as f32 })
    );
    assert!(
        collected[1].blocks.iter().all(|b| b.source == BlockSource::Ocr),
        "页 2 全部为 OCR 块"
    );
    assert!(!collected[1].blocks.is_empty(), "Mock 引擎扫描页应有识别块");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 深度流式的单页内存语义（不真测内存）：keep_raster_pages 流式收页，
/// 扫描页 data 完整（PNG 头 + 与批式逐字节一致——同一渲染图编码）且
/// meta.image_count 正确（= 已投递页图数）。
#[test]
fn pdf_streaming_keeps_single_page_memory_semantics() {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let shim = match prepare_renderer() {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("skip：{msg}");
            return;
        }
    };
    let dir = probe_dir("stream-raster");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let opts = PdfOptions {
        engine: Some(std::sync::Arc::new(MockRegionEngine)),
        keep_raster_pages: true,
        ..Default::default()
    };
    let old = std::env::var_os("PATH");
    if let Some(d) = &shim {
        let new = match old.as_ref() {
            Some(p) => format!("{}:{}", d.display(), p.to_string_lossy()),
            None => d.display().to_string(),
        };
        std::env::set_var("PATH", new);
    }
    let batch = parse_pdf(&pdf, &opts);
    let mut collected: Vec<Page> = Vec::new();
    let stream = parse_streaming(&pdf, &opts, &mut |page: Page| {
        collected.push(page);
        true
    });
    match old {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    // engine 组装段会回填 file_type（流式入口自述 "pdf"），基线补齐同值
    let mut batch_doc = PdfPlugin.assemble(&batch.expect("批式解析失败")).finalize();
    batch_doc.meta.file_type = "pdf".to_string();
    let meta = stream.expect("流式解析失败");

    assert_eq!(collected.len(), 2);
    assert!(collected[0].images.is_empty(), "文字层页不产渲染页图");
    assert_eq!(collected[1].images.len(), 1, "扫描页恰一张渲染页图");
    let data = &collected[1].images[0].data;
    assert!(!data.is_empty(), "渲染页字节非空");
    assert!(
        data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "应为 PNG 头"
    );
    assert_eq!(
        data,
        &batch_doc.pages[1].images[0].data,
        "流式与批式的渲染页字节一致（同一渲染图 PNG 编码，data 完整）"
    );
    assert_eq!(meta.image_count, 1, "image_count = 已投递页图数");
    assert_eq!(meta, batch_doc.meta, "keep_raster 件 meta 仍逐项一致");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 深度流式 sink 取消：页 1（文字层）投递后 false → Ok 返回（不报错）、
/// page_count == 1（被拒页计为已投递）、页 2 扫描页整段不产（Mock 引擎
/// recognize == 0——sink 取消同样截停算力：区间渲染与 OCR 不发生）、
/// warnings 记"用户中止于第 1 页"。无渲染依赖（页 2 不渲染）。
#[test]
fn pdf_streaming_sink_cancel_stops_compute() {
    let dir = probe_dir("stream-cancel");
    let pdf = dir.join("mixed.pdf");
    if sample::generate_mixed_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let engine = std::sync::Arc::new(CountingEngine::new());
    let opts = PdfOptions {
        mode: OcrMode::Auto,
        engine: Some(engine.clone()),
        ..Default::default()
    };
    let mut delivered = 0usize;
    let meta = parse_streaming(&pdf, &opts, &mut |_page: Page| {
        delivered += 1;
        false
    })
    .expect("取消是 Ok 语义，不应报错");
    assert_eq!(delivered, 1, "sink false 即停，余页不投");
    assert_eq!(meta.page_count, 1);
    assert_eq!(engine.count(), 0, "核心断言：sink 取消截停扫描页渲染与 OCR");
    let w = meta.extra.get("warnings").expect("应有中止告警");
    assert!(w.contains("用户中止于第 1 页"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

// -------------------------------------------------------------------------
// OCR 批量识别（PdfOptions.ocr_batch）：trait 批入口 + 吞吐旋钮
// -------------------------------------------------------------------------

/// 渲染依赖用例的公共壳：持 PATH_LOCK → 准备渲染器（真 pdftoppm 或
/// gs shim）→ shim 目录前插 PATH → 跑闭包 → 还原 PATH。渲染器不可用
/// 时返回 None（调用方 skip）。
fn with_renderer<T>(f: impl FnOnce() -> T) -> Option<T> {
    let _guard = PATH_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let shim = match prepare_renderer() {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("skip：{msg}");
            return None;
        }
    };
    let old = std::env::var_os("PATH");
    if let Some(d) = &shim {
        let new = match old.as_ref() {
            Some(p) => format!("{}:{}", d.display(), p.to_string_lossy()),
            None => d.display().to_string(),
        };
        std::env::set_var("PATH", new);
    }
    let out = f();
    match old {
        Some(p) => std::env::set_var("PATH", p),
        None => std::env::remove_var("PATH"),
    }
    Some(out)
}

/// n 页纯扫描件（无字体依赖；磁盘正常时生成不会失败，失败即 panic）。
fn scan_fixture(tag: &str, n: u32) -> (PathBuf, PathBuf) {
    let dir = probe_dir(tag);
    let pdf = dir.join("scan.pdf");
    sample::generate_scan_pages_pdf(&pdf, n).expect("扫描件生成失败");
    (dir, pdf)
}

/// 批探针引擎：分别计数 recognize_batch（次数 + 批内图数）与 recognize
/// 调用；识别文本 = 渲染图底灰定点读数（见 probe_text）——逐页底灰相
/// 异，识别文本即"图→页"绑定指纹，批序错排/结果错位在 batch=N 与 =1
/// 等价比对中必然漂移。覆写 recognize_batch（batch>1 路径）与 recognize
///（默认 1 路径 / intra_page 裁剪路径）各自计数、互不串账。
struct BatchProbeEngine {
    batch_calls: std::sync::atomic::AtomicUsize,
    batch_images: std::sync::atomic::AtomicUsize,
    single_calls: std::sync::atomic::AtomicUsize,
}

impl BatchProbeEngine {
    fn new() -> Self {
        Self {
            batch_calls: std::sync::atomic::AtomicUsize::new(0),
            batch_images: std::sync::atomic::AtomicUsize::new(0),
            single_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
    fn batch_calls(&self) -> usize {
        self.batch_calls.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn batch_images(&self) -> usize {
        self.batch_images.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn single_calls(&self) -> usize {
        self.single_calls.load(std::sync::atomic::Ordering::SeqCst)
    }
    /// 底灰定点采样：扫描页画布 (40,40)-(555,802)pt、条带集中在画布
    /// 上半部，页面相对点 (85%, 90%) 恒落在条带下方的平坦底色区——单点
    /// 读数即底灰（JPEG 平坦区噪声 ±1，远小于逐页 8 的底灰间距）。
    fn probe_text(image: &image::RgbaImage) -> String {
        let px = image.get_pixel(image.width() * 85 / 100, image.height() * 9 / 10);
        format!("底灰{}", px.0[0])
    }
    fn probe_line(image: &image::RgbaImage) -> crate::ocr::RecognizedLine {
        crate::ocr::RecognizedLine {
            text: Self::probe_text(image),
            score: 0.9,
            quad: [[0.0, 0.0], [100.0, 0.0], [100.0, 20.0], [0.0, 20.0]],
        }
    }
}

impl crate::ocr::OcrEngine for BatchProbeEngine {
    fn name(&self) -> &str {
        "batch-probe"
    }
    fn recognize(
        &self,
        image: &image::RgbaImage,
    ) -> std::result::Result<Vec<crate::ocr::RecognizedLine>, String> {
        self.single_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(vec![Self::probe_line(image)])
    }
    fn recognize_batch(
        &self,
        images: &[&image::RgbaImage],
    ) -> std::result::Result<Vec<Vec<crate::ocr::RecognizedLine>>, String> {
        self.batch_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.batch_images
            .fetch_add(images.len(), std::sync::atomic::Ordering::SeqCst);
        images
            .iter()
            .map(|im| Ok(vec![Self::probe_line(im)]))
            .collect::<std::result::Result<Vec<_>, String>>()
    }
}

/// 等价性金测：7 页全扫描件分别以 ocr_batch=3 与默认（=1）跑全管线
///（渲染→识别→组装→assemble→finalize），Document 逐页 PartialEq 相等
/// 且 meta 统计一致；页文本为逐页相异的底灰指纹——批序错排必然漂移。
#[test]
fn ocr_batch_output_equals_single_page() {
    let out = with_renderer(|| {
        let (dir, pdf) = scan_fixture("batch-eq", 7);
        let mk = |batch: usize| PdfOptions {
            mode: OcrMode::On,
            engine: Some(std::sync::Arc::new(BatchProbeEngine::new())),
            ocr_batch: batch,
            ..Default::default()
        };
        let mut d3 =
            PdfPlugin.assemble(&parse_pdf(&pdf, &mk(3)).expect("batch=3 解析失败")).finalize();
        d3.meta.file_type = "pdf".to_string();
        let mut d1 =
            PdfPlugin.assemble(&parse_pdf(&pdf, &mk(1)).expect("batch=1 解析失败")).finalize();
        d1.meta.file_type = "pdf".to_string();
        (dir, d3, d1)
    });
    let Some((dir, d3, d1)) = out else { return };
    assert_eq!(d3.pages.len(), 7);
    assert_eq!(d3.pages.len(), d1.pages.len(), "两轮页数一致");
    for (i, (p3, p1)) in d3.pages.iter().zip(d1.pages.iter()).enumerate() {
        assert_eq!(p3, p1, "第 {} 页 batch=3 与 batch=1 不相等", i + 1);
    }
    assert_eq!(d3.meta, d1.meta, "meta 统计一致");
    // 指纹校验：每页恰一条"底灰N"文本且 7 页互不相同（图→页绑定成立）
    let texts: Vec<&str> = d3.pages.iter().map(|p| p.text.as_str()).collect();
    assert!(
        texts.iter().all(|t| t.starts_with("底灰")),
        "页文本应为底灰指纹，实际：{texts:?}"
    );
    let distinct: std::collections::HashSet<_> = texts.iter().collect();
    assert_eq!(
        distinct.len(),
        7,
        "7 页指纹应互不相同（批序错排即漂移）：{texts:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 批调用计数：7 页全扫描件 batch=3 → recognize_batch 恰 3 次、批内图
/// 总数恰 7（3+3+1，段末自然截断）、单图 recognize 恰 0 次；默认
/// batch=1 与 0（视同 1）→ 单图 recognize 恰 7 次（现状路径）、批入口
/// 0 次——计数口径与现状完全一致。
#[test]
fn ocr_batch_call_counts() {
    let out = with_renderer(|| {
        let (dir, pdf) = scan_fixture("batch-count", 7);
        let run = |batch: usize| {
            let engine = std::sync::Arc::new(BatchProbeEngine::new());
            let opts = PdfOptions {
                mode: OcrMode::On,
                engine: Some(engine.clone()),
                ocr_batch: batch,
                ..Default::default()
            };
            parse_pdf(&pdf, &opts).expect("解析失败");
            engine
        };
        (dir, run(3), run(1), run(0))
    });
    let Some((dir, e3, e1, e0)) = out else { return };
    assert_eq!(e3.batch_calls(), 3, "7 页 batch=3 → 恰 3 批（3+3+1）");
    assert_eq!(e3.batch_images(), 7, "批内图总数 = 页数");
    assert_eq!(e3.single_calls(), 0, "batch>1 应全走批入口");
    for (label, e) in [("默认 batch=1", &e1), ("batch=0 视同 1", &e0)] {
        assert_eq!(e.single_calls(), 7, "{label}：逐页单图识别（现状路径）");
        assert_eq!(e.batch_calls(), 0, "{label}：不走批入口");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 混合路由：[扫描×3, 文字层, 扫描×2] 交错件 + batch=2 → 批只聚连续
/// OCR 页段（3 页段截断为 2+1、2 页段恰 1 批 → 恰 3 批共 5 图），文字
/// 层页零引擎调用（批内图总数 = 扫描页数）；5 个 OCR 页底灰指纹互不
/// 相同，证明识别结果仍按页序对位。
#[test]
fn ocr_batch_mixed_route_groups_consecutive_ocr_pages() {
    let dir = probe_dir("batch-mixed");
    let pdf = dir.join("interleaved.pdf");
    if sample::generate_interleaved_pdf(&pdf).is_none() {
        eprintln!("skip：无覆盖样例字符的 CJK 系统字体");
        return;
    }
    let out = with_renderer(|| {
        let engine = std::sync::Arc::new(BatchProbeEngine::new());
        let opts = PdfOptions {
            engine: Some(engine.clone()),
            ocr_batch: 2,
            ..Default::default()
        };
        let raw = parse_pdf(&pdf, &opts).expect("解析失败");
        (engine, raw)
    });
    let Some((engine, raw)) = out else {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    assert_eq!(raw.pages.len(), 6);
    // 引擎调用：3 批共 5 图 = 扫描页数；文字层页零调用
    assert_eq!(engine.batch_calls(), 3, "3页段(2+1) + 2页段(1批) → 恰 3 批");
    assert_eq!(engine.batch_images(), 5, "批内图总数 = 扫描页数，文字层页不进批");
    assert_eq!(engine.single_calls(), 0);
    // 页级路由语义：页 4 文字层 Pt，其余 OCR 页 Px 且全为 OCR 块
    for (i, rp) in raw.pages.iter().enumerate() {
        if i == 3 {
            assert_eq!(rp.coord_units, Some(CoordUnits::Pt), "页 4 应为文字层");
            assert!(!rp.items.is_empty(), "页 4 文字层直提不应为空");
            continue;
        }
        assert_eq!(
            rp.coord_units,
            Some(CoordUnits::Px { dpi: DEFAULT_DPI as f32 }),
            "页 {} 应走渲染+OCR",
            i + 1
        );
        assert!(
            rp.items.iter().all(|it| it.source == BlockSource::Ocr),
            "页 {} 应全部为 OCR 块",
            i + 1
        );
    }
    // 5 个 OCR 页的底灰指纹互不相同（页序对位）
    let fingerprints: std::collections::HashSet<&str> = raw
        .pages
        .iter()
        .enumerate()
        .filter(|(i, _rp)| *i != 3)
        .map(|(_, rp)| rp.items[0].text.as_str())
        .collect();
    assert_eq!(fingerprints.len(), 5, "OCR 页指纹应互不相同");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 批式取消截停：7 页全扫描件 batch=3，页 2 回调 false → 中止页保留、
/// 余页出占位；未识别的已渲染页不进引擎（批恰 1 次、图数恰 3 = 页 4-7
/// 未识别）。页 3 与页 1/2 同批、识别发生在取消前，其算力不可撤回，
/// 产出按页语义照常出占位。
#[test]
fn ocr_batch_cancel_stops_unrecognized_pages() {
    let out = with_renderer(|| {
        let (dir, pdf) = scan_fixture("batch-cancel", 7);
        let engine = std::sync::Arc::new(BatchProbeEngine::new());
        let opts = PdfOptions {
            mode: OcrMode::On,
            engine: Some(engine.clone()),
            ocr_batch: 3,
            on_progress: Some(std::sync::Arc::new(|done, _total| done < 2)),
            ..Default::default()
        };
        let raw = parse_pdf(&pdf, &opts).expect("取消是 Ok 语义，不应报错");
        (dir, engine, raw)
    });
    let Some((dir, engine, raw)) = out else { return };
    // 算力截停：仅页 1 触发的首批（3 图）进引擎，页 4-7 未识别
    assert_eq!(engine.batch_calls(), 1, "取消后不再发起新批");
    assert_eq!(engine.batch_images(), 3, "仅首批 3 图进引擎，页 4-7 未识别");
    assert_eq!(engine.single_calls(), 0);
    // 产出语义：页 1、2 保留，页 3-7 空占位（页号对齐）
    assert_eq!(raw.pages.len(), 7);
    assert!(!raw.pages[0].items.is_empty(), "页 1 已产出保留");
    assert!(!raw.pages[1].items.is_empty(), "页 2（中止页）已产出保留");
    for (i, page) in raw.pages.iter().enumerate().take(7).skip(2) {
        assert!(page.items.is_empty(), "页 {} 应为空占位", i + 1);
        let expected = (i + 1).to_string();
        assert_eq!(page.name.as_deref(), Some(expected.as_str()), "页号对齐");
    }
    let w = raw.meta.get("warnings").expect("应有中止告警");
    assert!(w.contains("用户中止于第 2 页"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 深度流式取消截停：7 页全扫描件 batch=3，页 2 sink 拒投 →
/// delivered==2、meta.page_count==2（被拒页计为已投递）、批恰 1 次
/// 图数恰 3（页 4-7 未识别的已渲染页不再进引擎）、warnings 记第 2 页。
#[test]
fn ocr_batch_streaming_cancel_stops_unrecognized_pages() {
    let out = with_renderer(|| {
        let (dir, pdf) = scan_fixture("batch-stream-cancel", 7);
        let engine = std::sync::Arc::new(BatchProbeEngine::new());
        let opts = PdfOptions {
            mode: OcrMode::On,
            engine: Some(engine.clone()),
            ocr_batch: 3,
            ..Default::default()
        };
        let mut delivered = 0usize;
        let meta = parse_streaming(&pdf, &opts, &mut |_page: Page| {
            delivered += 1;
            delivered < 2
        })
        .expect("取消是 Ok 语义，不应报错");
        (dir, engine, delivered, meta)
    });
    let Some((dir, engine, delivered, meta)) = out else { return };
    assert_eq!(delivered, 2, "页 1、2 投递，页 2 拒投即停");
    assert_eq!(meta.page_count, 2, "被拒页计为已投递");
    assert_eq!(engine.batch_calls(), 1, "取消后不再发起新批");
    assert_eq!(engine.batch_images(), 3, "仅首批 3 图进引擎，页 4-7 未识别");
    let w = meta.extra.get("warnings").expect("应有中止告警");
    assert!(w.contains("用户中止于第 2 页"), "实际告警：{w}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// 测试样例生成（金测件构造）
// ---------------------------------------------------------------------------

mod sample {
    use oxidize_pdf::text::Font;
    use oxidize_pdf::{Document, Image, Page};
    use std::path::Path;

    /// 样例页文本：两页，每页 2 行中文 + 1 行中英数字混排。
    pub const SAMPLE_PAGES: [&[&str]; 2] = [
        &[
            "深秋的校园格外安静，银杏叶铺满了整条林荫道。",
            "图书馆的阅览室里，学生们埋头写着各自的报告。",
            "docforge text-layer 2026 page-001 测试行",
        ],
        &[
            "会议室的灯一直亮到深夜，方案改到第七稿才定。",
            "他推开门，把打印好的文件放在桌上就走了。",
            "PDF fast-path probe 12345 abcDEF 第二页-002",
        ],
    ];

    fn font_candidates() -> Vec<std::path::PathBuf> {
        let mut v = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            v.push(std::path::PathBuf::from(home).join(".local/share/fonts/msyh.ttc"));
        }
        v.push("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into());
        v.push("/usr/share/fonts/wps-office/HYZYB5.ttf".into());
        // 文泉驿正黑：Debian/Ubuntu 默认 CJK 字体路径（ttc 抽面同 Noto）
        v.push("/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc".into());
        v
    }

    /// 生成两页中文文字层样例 PDF。无可用 CJK 字体时返回 None（测试侧 skip）。
    pub fn generate_text_pdf(path: &Path) -> Option<String> {
        let (mut doc, used) = doc_with_cjk_font()?;
        for lines in SAMPLE_PAGES {
            doc.add_page(text_page(lines));
        }
        doc.save(path).ok()?;
        Some(used)
    }

    /// 生成混合样例：页 1 文字层，页 2 纯图像（模拟扫描页）。
    /// 分类器应判出"页 2 需要 OCR"。
    pub fn generate_mixed_pdf(path: &Path) -> Option<String> {
        let (mut doc, used) = doc_with_cjk_font()?;
        doc.add_page(text_page(SAMPLE_PAGES[0]));

        // 合成"扫描页"：白底 + 深灰条带（模拟文字块）JPEG，内存编码
        let mut img = image::RgbImage::new(1200, 1600);
        for (_, _, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([248, 248, 244]);
        }
        for (x0, y0, w, h) in [
            (100, 150, 1000, 40),
            (100, 260, 800, 40),
            (100, 400, 1000, 300),
        ] {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    img.put_pixel(x, y, image::Rgb([40, 40, 40]));
                }
            }
        }
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .ok()?;
        let scan = Image::from_jpeg_data(jpeg).ok()?;
        let mut page = Page::a4();
        page.add_image("scan", scan);
        page.draw_image("scan", 40.0, 40.0, 515.0, 762.0).ok()?;
        doc.add_page(page);

        doc.save(path).ok()?;
        Some(used)
    }

    /// 生成页内混合样例（M4）：单页 A4，上半页 12 行文字层（循环复用
    /// SAMPLE_PAGES 两页文本，y 780→615），下半页嵌一个**部分区域**大图
    /// （400×300pt @ (60,40)，与文字层无重叠）。与 generate_mixed_pdf 的
    /// 整页图不同：整页图会被页级分类抓走整页 OCR，本件的关键是图只占
    /// 部分区域——页级分类应判为文字层页，图区交给页内分治。
    /// 位图 800×600px（480K < pdf-inspector template-image 阈值 500K）+
    /// 文字算子 12（≥ 分类器门槛 max(3,10)），双保险确保页不被判扫描页。
    pub fn generate_intra_mixed_pdf(path: &Path) -> Option<String> {
        let (mut doc, used) = doc_with_cjk_font()?;
        let mut page = Page::a4();
        let ctx = page.text();
        let mut lines: Vec<&str> = Vec::new();
        for _ in 0..2 {
            lines.extend_from_slice(SAMPLE_PAGES[0]);
            lines.extend_from_slice(SAMPLE_PAGES[1]);
        }
        for (i, line) in lines.iter().enumerate() {
            let _ = ctx
                .set_font(Font::Custom("CJK".into()), 12.0)
                .at(60.0, 780.0 - 15.0 * i as f64)
                .write(line);
        }
        // 部分区域大图：白底 + 深灰条带（给 OCR 留可识别纹理），内存 JPEG
        let mut img = image::RgbImage::new(800, 600);
        for (_, _, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([248, 248, 244]);
        }
        for (x0, y0, w, h) in [(80, 80, 640, 36), (80, 200, 500, 36), (80, 320, 640, 220)] {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    img.put_pixel(x, y, image::Rgb([40, 40, 40]));
                }
            }
        }
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .ok()?;
        let region = Image::from_jpeg_data(jpeg).ok()?;
        page.add_image("region", region);
        page.draw_image("region", 60.0, 40.0, 400.0, 300.0).ok()?;
        doc.add_page(page);

        doc.save(path).ok()?;
        Some(used)
    }

    /// 合成扫描页（页形态同 generate_mixed_pdf 页 2：全页图像 + 深灰条带），
    /// 底灰随 `index` 逐页递减 8（248−8·index，JPEG 平坦区噪声 ±1 远小于
    /// 间距）——页底灰即"图→页"指纹：批探针引擎按渲染图底灰回识别文本，
    /// 批序错排/结果错位在等价比对中必然漂移。返回 None = JPEG 编码/绘制
    /// 失败（调用方按生成失败处理）。图像名逐页唯一（防文档级资源同名覆盖）。
    fn scan_page(index: u32) -> Option<Page> {
        let gray = 248u8.saturating_sub((index as u8).saturating_mul(8));
        let mut img = image::RgbImage::new(1200, 1600);
        for (_, _, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([gray, gray, gray]);
        }
        for (x0, y0, w, h) in [
            (100, 150, 1000, 40),
            (100, 260, 800, 40),
            (100, 400, 1000, 300),
        ] {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    img.put_pixel(x, y, image::Rgb([40, 40, 40]));
                }
            }
        }
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .ok()?;
        let scan = Image::from_jpeg_data(jpeg).ok()?;
        let name = format!("scan{index}");
        let mut page = Page::a4();
        // add_image 收 impl Into<String>（泛型无 deref 强转），须显式 as_str
        page.add_image(name.as_str(), scan);
        page.draw_image(&name, 40.0, 40.0, 515.0, 762.0).ok()?;
        Some(page)
    }

    /// 生成 n 页纯扫描件（无文字层、无字体依赖）：每页同 generate_mixed_pdf
    /// 页 2 形态，底灰逐页 -8 作页序指纹（见 scan_page）。ocr_batch 批量
    /// 用例的主件——OcrMode::On 全页走渲染+OCR。返回值语义同 generate_*：
    /// None = 保存失败。
    pub fn generate_scan_pages_pdf(path: &Path, n: u32) -> Option<String> {
        let mut doc = Document::new();
        for i in 0..n {
            doc.add_page(scan_page(i)?);
        }
        doc.save(path).ok()?;
        Some("scan-pages（无字体依赖）".to_string())
    }

    /// 生成 OCR/文字层交错件：[扫描×3, 文字层, 扫描×2] 共 6 页。ocr_batch
    /// 混合路由用例的主件——批只聚连续 OCR 页段（3 页段截断 2+1；2 页段
    /// 恰 1 批），文字层页不进批。
    pub fn generate_interleaved_pdf(path: &Path) -> Option<String> {
        let (mut doc, used) = doc_with_cjk_font()?;
        for i in 0..3 {
            doc.add_page(scan_page(i)?);
        }
        doc.add_page(text_page(SAMPLE_PAGES[0]));
        for i in 3..5 {
            doc.add_page(scan_page(i)?);
        }
        doc.save(path).ok()?;
        Some(used)
    }

    /// 一页文字：A4，行高 30pt，从 y=780 向下排。
    fn text_page(lines: &[&str]) -> Page {
        let mut page = Page::a4();
        let ctx = page.text();
        for (i, line) in lines.iter().enumerate() {
            let _ = ctx
                .set_font(Font::Custom("CJK".into()), 14.0)
                .at(60.0, 780.0 - 30.0 * i as f64)
                .write(line);
        }
        page
    }

    /// 构建注册了覆盖样例全部字符的 CJK 字体的 Document。
    /// 逐候选尝试：注册 → 查缺字形 → 缺字/失败换下一个。ttc 集合先抽第 0 面。
    pub(crate) fn doc_with_cjk_font() -> Option<(Document, String)> {
        let all_text: String = SAMPLE_PAGES
            .iter()
            .flat_map(|p| p.iter())
            .flat_map(|s| s.chars())
            .collect();
        for cand in font_candidates() {
            if !cand.is_file() {
                continue;
            }
            let Ok(raw) = std::fs::read(&cand) else { continue };
            let data = if is_ttc(&raw) {
                match extract_ttc_face(&raw, 0) {
                    Some(d) => d,
                    None => continue,
                }
            } else {
                raw
            };
            let mut doc = Document::new();
            if doc.add_font_from_bytes("CJK", data).is_err() {
                continue;
            }
            if doc.font_missing_glyphs("CJK", &all_text).is_empty() {
                return Some((doc, cand.to_string_lossy().into_owned()));
            }
        }
        None
    }

    fn is_ttc(data: &[u8]) -> bool {
        data.len() >= 4 && &data[0..4] == b"ttcf"
    }

    /// 从 TrueType Collection 抽出第 `index` 个成员为单体 sfnt。
    ///
    /// ttcf 头 = 'ttcf' + 版本 + 成员数 + 各成员偏移；每个成员本身是完整
    /// sfnt（头 + 表目录 + 表数据）。抽面 = 依偏移读出成员的表目录，重建
    /// 单体文件（表 offset 重写、4 字节对齐；PDF 嵌入不校验内部 checksum，
    /// 置 0 即可——oxidize-pdf 不支持 .ttc，故必须抽面）。
    fn extract_ttc_face(data: &[u8], index: u32) -> Option<Vec<u8>> {
        if data.len() < 12 {
            return None;
        }
        let count = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
        let offset_entry = 12 + index as usize * 4;
        if index as usize >= count || offset_entry + 4 > data.len() {
            return None;
        }
        let member_off = u32::from_be_bytes(data[offset_entry..offset_entry + 4].try_into().ok()?)
            as usize;
        if member_off + 12 > data.len() {
            return None;
        }
        let num_tables =
            u16::from_be_bytes(data[member_off + 4..member_off + 6].try_into().ok()?) as usize;
        let dir_len = 12 + num_tables * 16;
        if member_off + dir_len > data.len() {
            return None;
        }
        // 各表 (tag, 数据切片)
        let mut tables: Vec<([u8; 4], &[u8])> = Vec::with_capacity(num_tables);
        for t in 0..num_tables {
            let rec = member_off + 12 + t * 16;
            let tag = [data[rec], data[rec + 1], data[rec + 2], data[rec + 3]];
            let off = u32::from_be_bytes(data[rec + 8..rec + 12].try_into().ok()?) as usize;
            let len = u32::from_be_bytes(data[rec + 12..rec + 16].try_into().ok()?) as usize;
            let end = off.checked_add(len)?;
            if end > data.len() {
                return None;
            }
            tables.push((tag, &data[off..end]));
        }
        // 重建单体 sfnt：sfnt 头原样 + 表目录（offset 重写、checksum 置 0）+ 表数据
        let padded_dir = (dir_len + 3) & !3;
        let total: usize = padded_dir
            + tables
                .iter()
                .map(|(_, d)| (d.len() + 3) & !3)
                .sum::<usize>();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&data[member_off..member_off + 12]);
        let mut cursor = padded_dir;
        for (tag, d) in &tables {
            out.extend_from_slice(tag);
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(&(cursor as u32).to_be_bytes());
            out.extend_from_slice(&(d.len() as u32).to_be_bytes());
            cursor += (d.len() + 3) & !3;
        }
        out.resize(padded_dir, 0);
        for (_, d) in &tables {
            out.extend_from_slice(d);
            while out.len() % 4 != 0 {
                out.push(0);
            }
        }
        Some(out)
    }
}
