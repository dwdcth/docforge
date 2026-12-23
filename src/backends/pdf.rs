// PDF 后端：页级混合路由 + OCR 引擎接入（feature = "pdf"）。
//
// 页级路由流程**参考 rumi-ocr `ocr/src/pdf_route.rs` 的设计重新实现**
//（docparse-plan §12：rumi 为 MulanPSL-2.0，仅设计参考，不复制源码）：
// pdf-inspector 逐页分类 → 文字层页直提（TextLayer 块）→ 扫描页按连续区间
// hayro 纯 Rust 进程内光栅化 + OcrEngine 识别（Ocr 块带 confidence，零外部工具）。
//
// # 坐标系契约
//
// pdf-inspector 的 TextItem 坐标 = **可见页框（CropBox∩MediaBox）内、左下角
// 为原点、y 向上、单位 PDF 点（1/72 英寸）**；y 对水平文本是基线（下缘），
// height 是 em 高。其公开 API 不暴露页框高度，无法在渲染图像的左上原点
// 坐标系间换算，故：
// - 文字层页 `Page.coord_units = Some(CoordUnits::Pt)`：保持 pdf-inspector
//   原坐标系（Rect 的 y0 = PDF 空间较小值 = 行的下缘）；
// - OCR 页 `Some(CoordUnits::Px { dpi })`：渲染图像坐标（左上原点），
//   dpi 即渲染分辨率，可换算回 PDF 点（pt = px / dpi * 72）。
// - 混合页（页内分治，M4 实验特性 `intra_page`）统一 `Some(CoordUnits::Pt)`：
//   文字层坐标零损耗；OCR 行 bbox 由整页渲染像素按 dpi 精确缩放 + y 翻转
//   回 PDF 点（pt = px * 72 / dpi），含 ±1px 取整误差。
// 同一文档两坐标系并存，消费者按 `Page.coord_units` 区分（归一化坐标列为
// 远期重构项，docparse-plan §14 Q1）。
//
// 已知限制：`/Rotate ≠ 0` 页的混合分治本轮不判旋转（文字行 rotation 本轮
// 不读），此类页 OCR 块坐标可能失真，后续版本补。
//
// # rumi 集成增强
//
// - `Block.quad` 四点框直通：扫描页 OCR 行 `RecognizedLine.quad` 原样进
//   RawTextItem/Block（旋转保真）；文字层路径恒 None。页内分治（M4）的
//   OCR 行也不出 quad——其四点框在裁剪图局部 px 系，直通会与混合页统一
//   Pt 的 `coord_units` 语义冲突（见 crop_and_ocr_region 注释）。
// - `PdfOptions.on_progress` 页级进度/取消：逐页生产循环每页产出即回调
//   （页序单调），false 取消——三层截停点止住后续算力（见"逐页懒式管线"），
//   已产出页照常返回，余页出空占位保持页号对齐，warnings 记中止标记
//  （Ok 语义，不报错）。
// - `PdfOptions.keep_raster_pages` 扫描页渲染图保留：与 OCR 消费同一渲染
//   图，PNG 字节进该页 RawPage.images（assemble 透传 Page.images）。
// - `PdfOptions.ocr_batch` OCR 批量识别（吞吐 vs 首页延迟旋钮）：连续扫描
//   页渲染后攒 N 页一次 `OcrEngine::recognize_batch` 再逐页组装投递（默认
//   1 = 逐页 recognize，行为与单页路径逐字节一致；0 视同 1）。投递序与页
//   级回调序不变，到达粒度变批——批内页全部识别完才产出，首页延迟随 N 增
//   大；取消/进度检查点仍在页粒度（批间与区间渲染前，取消时已渲染未识别
//   的页不进引擎）；批只聚连续 OCR 页段，文字层页照旧单页直提不进批（7 页
//   OCR、batch=3 → 3+3+1）。引擎须覆写 recognize_batch 才有真批红利（默认
//   实现逐图循环，行为等价）。
// - `parse_streaming` pdf 深度流式入口：懒式循环逐页产 Page 直接投递 sink
//   （RawDoc 不攒，峰值内存 = 单页，含 keep_raster_pages 的页图），统计按
//   已投递页回填；sink false 与 on_progress false 同一截停语义。批式与
//   流式共用同一单页生产循环体（PageProducer::produce_page）。
//
// # 逐页懒式管线（取消即截停算力）
//
// parse_pdf 不再"先全算后组装"，而是分类后按页序逐页生产、每页产出即回调。
// on_progress 返回 false 置取消标志后，三层截停点让后续算力不再发生：
// 1. 懒提取：首个文字层页到达才调批量文字提取（一次全量缓存供后续页查缓存）；
//    取消发生在提取前则整段提取不发生；
// 2. 区间粒度渲染：扫描页保持连续区间合并渲染（一次 pdftoppm -f/-l，性能位，
//    无取消损耗）；取消先于区间首页则整段渲染不发起；
// 3. 逐页 OCR 检查点：区间渲染是子进程一次性出全区间、无法逐页拆分，但区间
//    内每页 OCR（算力大头）前查取消，取消即止；keep_raster_pages 的 PNG
//    编码随之跳过。ocr_batch > 1 时该检查点即"批间"检查——新一批识别前查
//    取消，已渲染未识别的页不进引擎（取消所在批内已识别页的算力发生在
//    取消前，不可撤回，其产出按页语义照常出占位/保留）。
// 已产出页保留，余页空占位（页号对齐），warnings 记中止页（Ok 语义）。

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use pdf_inspector::extractor::{group_into_lines_preserving_all_text, ItemType};
use pdf_inspector::{DetectionConfig, ScanStrategy};

use crate::error::{DocError, ErrorCode, Result};
use crate::model::{blocks_to_text, Block, BlockKind, BlockSource, CoordUnits, DocMeta, Document,
    Page, Rect};
use crate::ocr::{OcrEngine, RecognizedLine};
use crate::plugin::{FormatPlugin, ParseCapability, RawDoc, RawImage, RawPage, RawTextItem};
use crate::registry::Registry;

/// 默认渲染 DPI（A4 @200dpi ≈ 1654×2339，与 rumi 实践一致）。
pub const DEFAULT_DPI: u32 = 200;

/// PDF 页级路由模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OcrMode {
    /// 逐页判定：文字层页直提，扫描页渲染 + OCR（默认）。
    #[default]
    Auto,
    /// 全部页渲染 + OCR（强制慢路径，行为等价 rumi `--force-raster`）。
    On,
    /// 仅文字层；扫描页产空页并记 warnings（不报错）。
    Off,
}

/// PDF 后端选项。
#[derive(Clone)]
pub struct PdfOptions {
    pub mode: OcrMode,
    /// 扫描页渲染 DPI（`CoordUnits::Px` 的 dpi 随此值）。
    pub dpi: u32,
    /// OCR 引擎（`Auto`/`On` 且存在扫描页时必需；`Off` 不用）。
    pub engine: Option<Arc<dyn OcrEngine>>,
    /// M4 页内混合路由（实验特性）：文字层页内未被文字覆盖的大图区做
    /// 整页渲染 + 分区域 OCR。仅 `OcrMode::Auto` 且存在引擎时生效；
    /// 默认 false，行为与现状（纯页级路由）完全等价。
    pub intra_page: bool,
    /// 页级进度回调：每页处理完成时回调 (已处理页数, 总页数)；返回 false
    /// 取消解析——此后不再发起文字层提取、区间渲染与 OCR（已开始的当前
    /// 区间渲染不中断，区间内余页 OCR 逐页截停）；已产出页保留，余页出空
    /// 占位保持页号对齐，warnings 附"用户中止于第 N 页"（Ok 语义，不报错）。
    /// 页序单调；全同步，实现方不得在回调里再调本引擎。
    pub on_progress: Option<std::sync::Arc<dyn Fn(u32, u32) -> bool + Send + Sync>>,
    /// 扫描页渲染图保留：true 时渲染页的 PNG 字节进该页 Page.images
    ///（Image.data，ext="png"）——原文/译文对照预览类需求。默认 false。
    /// 注意 IR 的 JSON 序列化会 base64 编码图片字节，输出体积随之增大。
    pub keep_raster_pages: bool,
    /// OCR 批量识别页数（吞吐 vs 首页延迟旋钮）：连续扫描页渲染后攒 N 页
    /// 一次 [`OcrEngine::recognize_batch`]，批内页全部识别完才逐页组装投递
    /// （投递序/页级回调序不变，页序单调；首页延迟随 N 增大——吞吐换延迟）。
    /// 默认 1 = 逐页 [`OcrEngine::recognize`]（调用序与单页路径逐字节一致，
    /// 引擎不覆写批入口时行为完全等价）；0 视同 1。语义细节：
    /// - 取消/进度检查点仍在页粒度：批间（新批识别前）与区间渲染前逐页检查
    ///   `on_progress` / 流式 sink 取消；取消时已渲染未识别的页不进引擎
    ///   （算力截停）；取消所在批内已识别页的算力发生在取消前、不可撤回，
    ///   其中止页之后的产出照语义出占位；
    /// - 混合路由文档批只聚连续 OCR 页段：文字层页照旧单页直提、不进批，
    ///   批大小按连续段截断（7 页 OCR、batch=3 → 3+3+1）；
    /// - `keep_raster_pages` / `intra_page` 与批正交：批内（行, 渲染图）按
    ///   页序驻留至各页组装（峰值不高于既有区间渲染驻留），页内分治的区域
    ///   裁剪仍逐图 recognize；
    /// - 真批红利要求引擎覆写 `recognize_batch`（GPU batch inference），
    ///   默认实现逐图循环仅省接口不改算力。
    pub ocr_batch: usize,
}

impl Default for PdfOptions {
    fn default() -> Self {
        Self {
            mode: OcrMode::Auto,
            dpi: DEFAULT_DPI,
            engine: None,
            intra_page: false,
            on_progress: None,
            keep_raster_pages: false,
            ocr_batch: 1,
        }
    }
}

/// 注册 pdf 后端（解析能力 + 文档插件）到 `registry`。
pub fn register(registry: &mut Registry, opts: PdfOptions) {
    use std::sync::Arc as StdArc;
    let cap: StdArc<dyn ParseCapability> = StdArc::new(PdfParseCapability { opts });
    if let Err(e) = registry.register_parse(cap, None) {
        panic!("pdf 后端注册失败：{e}");
    }
    registry.register_plugin(StdArc::new(PdfPlugin));
}

// ---------------------------------------------------------------------------
// 解析能力：文件 → RawDoc（页级路由全流程）
// ---------------------------------------------------------------------------

struct PdfParseCapability {
    opts: PdfOptions,
}

impl ParseCapability for PdfParseCapability {
    fn id(&self) -> &str {
        "pdf-inspector"
    }

    fn formats(&self) -> &[&str] {
        &["pdf"]
    }

    fn parse(&self, path: &Path) -> Result<RawDoc> {
        parse_pdf(path, &self.opts)
    }
}

/// 页级路由主流程（逐页懒式管线，见模块头"逐页懒式管线"节）。
/// 全量批式：逐页生产攒 RawDoc 返回（深度流式变体见 [`parse_streaming`]）。
fn parse_pdf(path: &Path, opts: &PdfOptions) -> Result<RawDoc> {
    let mut producer = PageProducer::new(path, opts)?;
    let mut pages: Vec<RawPage> = Vec::with_capacity(producer.page_count as usize);
    for p in 1..=producer.page_count {
        // 占位页（取消后）不回调——回调只发生在真实页产出点（与旧实现一致）
        let already_canceled = producer.is_canceled();
        let page = producer.produce_page(p)?;
        pages.push(page);
        if !already_canceled {
            producer.report(p);
        }
    }
    producer.push_abort_warning();
    let needs_ocr = producer.needs_ocr();
    let mut meta = std::collections::HashMap::new();
    if let Some(w) = producer.warnings.pop() {
        meta.insert("warnings".to_string(), w);
    }
    Ok(RawDoc { pages, meta, needs_ocr })
}

/// pdf 深度流式：懒式管线的逐页循环直接产 Page 投递 sink（RawDoc 不攒），
/// 峰值内存 = 单页（含 keep_raster_pages 的页图）。与 engine 层通用流式
/// [`crate::engine::DocumentEngine::parse_streaming`] 的差异：绕过 RawDoc /
/// assemble 全量驻留，页产即吐——千页扫描件 + keep_raster_pages 全量驻留
/// 爆内存的最坏场景由本入口根治。rumi 等消费者调用指引：pdf 用本深度版
///（engine 层通用版对 pdf 同样正确，只是省不掉 RawDoc 阶段），其余格式用
/// engine 层通用版。
///
/// # 语义
/// - 逐页 produce → sink 投递 → on_progress 回调（页级回调与 sink 投递同
///   点，页序单调）→ 取消检查。sink 返回 false 与 on_progress 返回 false
///   同一截停语义：余页不产不投（三层截停点全部生效：懒提取 / 区间渲染 /
///   逐页 OCR），warnings 记"用户中止于第 N 页"（与批式取消同文案，
///   Ok 语义不报错）。
/// - DocMeta 统计按已投递页回填（复用 [`Document::finalize`]；被拒页已送达
///   sink，计为已投递）。统计幽灵只保留 finalize 读取的字段（text /
///   images 条数 / ocr_text），PNG 字节随投递释放。
/// - 预检与批式一致：文件缺失 / 扫描页缺引擎的 Err 先于任何页产出；取消
///   后余页不出占位（流式无 Document 可对齐，直接停止投递）。
pub fn parse_streaming(
    path: &std::path::Path,
    opts: &PdfOptions,
    sink: &mut dyn FnMut(Page) -> bool,
) -> Result<DocMeta> {
    let mut producer = PageProducer::new(path, opts)?;
    let mut stats = crate::engine::StreamingStats::default();
    for p in 1..=producer.page_count {
        if producer.is_canceled() {
            break; // 流式：取消后余页不产不投（占位页无消费方）
        }
        let raw_page = producer.produce_page(p)?;
        // 单页组装（零克隆 move）→ 流式统计累加 → 投递
        let page = assemble_single(raw_page);
        stats.record(&page);
        if !sink(page) {
            producer.cancel_at(p);
            break;
        }
        // 页级进度回调（与 sink 投递同点）；false 已置取消，循环头停止
        if !producer.report(p) {
            break;
        }
    }
    producer.push_abort_warning();

    let mut meta = DocMeta { file_type: "pdf".to_string(), ..Default::default() };
    stats.apply_to(&mut meta);
    if let Some(w) = producer.warnings.pop() {
        meta.extra.insert("warnings".to_string(), w);
    }
    Ok(meta)
}

/// 单页组装（消费版）：流式逐页 RawPage → Page，零克隆搬运。
fn assemble_single(rp: RawPage) -> Page {
    assemble_raw_page_owned(rp)
}

fn assemble_raw_page_owned(rp: RawPage) -> Page {
    let blocks: Vec<Block> = rp
        .items
        .into_iter()
        .filter(|i| !i.text.trim().is_empty())
        .map(|i| Block {
            kind: BlockKind::Paragraph,
            content: i.text,
            bbox: i.bbox,
            quad: i.quad,
            confidence: i.confidence,
            source: i.source,
            meta: i.meta,
            ..Default::default()
        })
        .collect();
    let text = blocks_to_text(&blocks, "\n");
    let images: Vec<crate::model::Image> = rp
        .images
        .into_iter()
        .map(|im| crate::model::Image {
            data: im.data,
            bbox: im.bbox,
            ocr_text: im.ocr_text,
            ..Default::default()
        })
        .collect();
    Page {
        name: rp.name,
        blocks,
        text,
        images,
        coord_units: rp.coord_units,
        ..Default::default()
    }
}

/// 一次区间渲染的在途产物（`pdftoppm -f F -l L` 一次出全区间，区间内逐页
/// 消费）。
struct PendingInterval {
    /// 下一个待消费的页号（消费点对不上时防御性重渲染新区间；正常流程恒
    /// 与扫描页号同步推进）。
    next_page: u32,
    /// 渲染产物按页序，消费完即弃（流式峰值内存的关键：区间图不跨区间驻留）。
    images: std::vec::IntoIter<image::RgbaImage>,
}

type TextLayerCache = (Vec<Vec<RawTextItem>>, Vec<Vec<pdf_inspector::TextItem>>);

/// 逐页生产上下文：懒式管线的可变状态（懒提取缓存 / 区间渲染产物 / 取消
/// 标志 / 告警）。[`parse_pdf`]（全量批式）与 [`parse_streaming`]（深度
/// 流式）共用同一循环体——单页生产在 [`PageProducer::produce_page`]，
/// on_progress 回调点由驱动方决定（批式 = 页产出即回调；流式 = sink 投递
/// 后回调）。
struct PageProducer<'a> {
    path: &'a Path,
    opts: &'a PdfOptions,
    page_count: u32,
    /// 实际走渲染+OCR 的页（Off 模式恒空）。
    raster_pages: HashSet<u32>,
    /// 分类器判定"需要 OCR"的页（Off 告警与 needs_ocr 标记用）。
    scan_detected: Vec<u32>,
    /// 文字层页集合（懒提取的范围参数）。
    text_pages: HashSet<u32>,
    /// 懒提取缓存：首个文字层页到达才一次性全量提取并缓存（取消发生在
    /// 提取前则整段提取算力不发生）。第二项为按页分箱的 Image 占位（1 基页号
    /// 对应下标 `p - 1`），供 `intra_page` O(1) 查找。
    text_cache: Option<TextLayerCache>,
    /// 懒初始化的 `hayro` PDF 对象（整份 PDF 只读盘解析一次，供多个扫描区间及
    /// `intra_page` 页内分治复用）。
    hayro_pdf: Option<hayro::hayro_syntax::Pdf>,
    /// 区间渲染在途产物（扫描区间首页到达时整段渲染，区间内逐页消费）。
    pending: Option<PendingInterval>,
    /// 批量识别在途结果：连续 OCR 页段按 `PdfOptions.ocr_batch` 分批识别后
    /// 的（识别行, 渲染图）页序队列，[`Self::produce_page`] 逐页弹出组装。
    /// 队列空 = 下一个扫描页是新一批首页；批内渲染图驻留至各页消费
    ///（keep_raster_pages 的 PNG 编码随页组装时做，峰值不高于既有区间
    /// 渲染驻留——批只是把区间产物头部分批挪出）。默认 ocr_batch=1 时
    /// 队列粒度 1:1，调用序与旧单页路径逐字节一致。
    batch_results: VecDeque<(Vec<RecognizedLine>, image::RgbaImage)>,
    /// 取消标志：on_progress 返回 false 或流式 sink 返回 false 即置位；
    /// 各截停点只读。
    canceled: bool,
    /// 中止页（最后一条进度回调 / sink 拒绝的页号），warnings 用。
    cancelled_at: Option<u32>,
    /// 告警缓冲（Off 模式扫描页 / 页内分治降级 / 中止标记）。
    warnings: Vec<String>,
}

impl<'a> PageProducer<'a> {
    /// 预检 + 分类 + 前置告警：文件存在（Unsupported 终止码，不进解析
    /// 循环）、页级分类、Off 模式扫描页告警入列、扫描页引擎预检。批式与
    /// 流式共用——Err 一律先于任何页产出 / 回调（与旧实现一致）。
    fn new(path: &'a Path, opts: &'a PdfOptions) -> Result<Self> {
        // 预检走终止码 Unsupported：文件不存在是确定性结论，不能被兜底后端掩盖
        if !path.is_file() {
            return Err(DocError {
                code: ErrorCode::Unsupported,
                message: format!("文件不存在：{}", path.display()),
                attempts: vec![],
            });
        }

        let Classification { page_count, raster: raster_pages, scan_detected } =
            classify(path, opts.mode)?;
        let mut warnings = Vec::new();

        // Off 模式：探测出的扫描页不渲染不报错，记告警（页不出块）。先于生产
        // 循环入列（meta 只保留末条告警，取消标记最后入列优先，与旧实现一致）。
        if opts.mode == OcrMode::Off && !scan_detected.is_empty() {
            warnings.push(format!(
                "扫描页未 OCR（mode=Off）：第 {} 页",
                scan_detected
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        }

        // 扫描页需 OCR 引擎：预检保持 Err 先于任何页产出/回调（与旧实现一致）
        if !raster_pages.is_empty() {
            opts.engine.as_ref().ok_or_else(|| DocError {
                code: ErrorCode::Unsupported,
                message: format!(
                    "第 {} 页需 OCR 引擎：开启 ocr-oar feature 或在 PdfOptions.engine 注入 OcrEngine",
                    raster_pages.iter().min().unwrap()
                ),
                attempts: vec![],
            })?;
        }

        // 文字层页集合（Off 模式 raster 集为空 → 全部页走文字层）
        let text_pages: HashSet<u32> =
            (1..=page_count).filter(|p| !raster_pages.contains(p)).collect();
        Ok(Self {
            path,
            opts,
            page_count,
            raster_pages,
            scan_detected,
            text_pages,
            text_cache: None,
            hayro_pdf: None,
            pending: None,
            batch_results: VecDeque::new(),
            canceled: false,
            cancelled_at: None,
            warnings,
        })
    }

    fn is_canceled(&self) -> bool {
        self.canceled
    }

    /// 进度回调统一包装：页序单调，false 置取消并记中止页（触发回调的
    /// 当前页已产出）。
    fn report(&mut self, done: u32) -> bool {
        let Some(cb) = self.opts.on_progress.as_ref() else { return true };
        if cb(done, self.page_count) {
            true
        } else {
            self.canceled = true;
            self.cancelled_at = Some(done);
            false
        }
    }

    /// 流式 sink 拒绝续投：与 on_progress false 同一截停语义（中止页 = 该页）。
    fn cancel_at(&mut self, done: u32) {
        self.canceled = true;
        self.cancelled_at = Some(done);
    }

    /// 中止告警（生产循环结束后调用；最后入列，meta 只保留末条告警时优先）。
    fn push_abort_warning(&mut self) {
        if let Some(done) = self.cancelled_at {
            self.warnings
                .push(format!("用户中止于第 {done} 页（共 {} 页）", self.page_count));
        }
    }

    /// 分类结论派生标记：存在"需要 OCR 却未 OCR"的页。
    fn needs_ocr(&self) -> bool {
        !self.raster_pages.is_empty()
            || (self.opts.mode == OcrMode::Off && !self.scan_detected.is_empty())
    }

    /// 单页生产（原 parse_pdf 循环体单页化）。取消后余页出空占位（页号
    /// 对齐）；扫描页到达时若无在途区间产物则发起区间渲染（一次 pdftoppm），
    /// 区间内按 `ocr_batch` 攒批消费渲染产物进 OCR（批结果队列页序弹出，
    /// 见 [`Self::batch_results`]；默认 1 时与旧单页路径逐字节一致）。不
    /// 回调 on_progress——回调点由驱动方决定（批式：产出即回调；流式：
    /// sink 投递后回调），批量路径因此对两处驱动同享。
    fn produce_page(&mut self, p: u32) -> Result<RawPage> {
        // 截停点（页级）：取消后余页全部空占位——不再回调、不再提取、
        // 不再发起区间渲染（占位保持页号对齐）
        if self.canceled {
            return Ok(RawPage { name: Some(p.to_string()), ..Default::default() });
        }
        let path = self.path;
        let opts: &PdfOptions = self.opts;

        if self.raster_pages.contains(&p) {
            // 扫描页：连续区间合并渲染（一次 pdftoppm -f/-l，性能位，无取消
            // 损耗）。取消只能经由驱动方回调 / sink 置位，本函数入口未取消
            // 才进入本分支——"区间渲染前查取消"由此覆盖：取消页起的区间
            // 整段不发起渲染。批结果队列非空说明本页的（行, 渲染图）已在
            // 前一批中备好，跳过重渲染检查（批量取图会把 pending.next_page
            // 推进到本页之后，单看页号会误判"消费点对不上"）。
            if self.batch_results.is_empty()
                && self.pending.as_ref().is_none_or(|pi| pi.next_page != p)
            {
                let mut last = p;
                while last < self.page_count && self.raster_pages.contains(&(last + 1)) {
                    last += 1;
                }
                let pdf = match self.hayro_pdf.as_ref() {
                    Some(pdf) => pdf,
                    None => {
                        self.hayro_pdf = Some(open_hayro_pdf(path)?);
                        self.hayro_pdf.as_ref().expect("just initialized")
                    }
                };
                let images = render_pages_from_pdf(pdf, p, last, opts.dpi)?;
                self.pending = Some(PendingInterval { next_page: p, images: images.into_iter() });
            }
            // 截停点（逐页 OCR / 批间）：OCR 是算力大头，取消后余页不再进
            // 引擎，keep_raster_pages 的 PNG 编码随之跳过（余页占位由驱动方
            // 逐页补出——批式；流式直接停止投递）。ocr_batch > 1 时本检查点
            // 即"批间"检查：取消后的占位页在函数入口返回，走不到这里，已
            // 渲染未识别的页由此不进引擎。
            let engine = opts.engine.as_ref().expect("扫描页引擎已预检");
            // 批结果队列空 = 本页是连续 OCR 页段内新一批的首页：自区间产物
            // 头取 min(ocr_batch, 区间余量) 张渲染图一次识别，结果（含各页
            // 渲染图）按页序入队供本页与后续页弹出组装。批大小按连续段自然
            // 截断（区间 = 连续扫描页段全长，段末批 < ocr_batch）。ocr_batch
            // =1 走单图 recognize——调用序与旧单页路径逐字节一致（Mock 只
            // 覆写 recognize 亦正确计数）。区间产物短少（损坏件防御）时
            // 首图缺失仍报 Corrupt；中段短少由下方入队长度自然缩短、后续页
            // 经"消费点对不上防御性重渲染"推进，不无限循环。
            if self.batch_results.is_empty() {
                let batch_n = opts.ocr_batch.max(1); // 0 视同 1
                let mut imgs: Vec<image::RgbaImage> = Vec::with_capacity(batch_n);
                let interval_done;
                {
                    let pi = self.pending.as_mut().expect("区间渲染产物在途");
                    while imgs.len() < batch_n {
                        let Some(img) = pi.images.next() else {
                            break;
                        };
                        imgs.push(img);
                    }
                    pi.next_page += imgs.len() as u32;
                    interval_done = pi.images.as_slice().is_empty();
                }
                if interval_done {
                    self.pending = None; // 区间产物消费完即弃（不跨区间驻留）
                }
                if imgs.is_empty() {
                    return Err(DocError {
                        code: ErrorCode::Corrupt,
                        message: format!("区间渲染产物与页数不齐（第 {p} 页）"),
                        attempts: vec![],
                    });
                }
                let per_page = if batch_n == 1 {
                    vec![engine.recognize(&imgs[0]).map_err(|e| DocError {
                        code: ErrorCode::Unknown,
                        message: e,
                        attempts: vec![],
                    })?]
                } else {
                    let refs: Vec<&image::RgbaImage> = imgs.iter().collect();
                    engine.recognize_batch(&refs).map_err(|e| DocError {
                        code: ErrorCode::Unknown,
                        message: e,
                        attempts: vec![],
                    })?
                };
                for (img, lines) in imgs.into_iter().zip(per_page) {
                    self.batch_results.push_back((lines, img));
                }
            }
            let (lines, img) = self
                .batch_results
                .pop_front()
                .expect("批结果队列非空（上分支刚保证）");
            let items = lines.into_iter().map(|l| {
                let bbox = l.axis_rect();
                RawTextItem {
                    text: l.text,
                    bbox: Some(bbox),
                    quad: Some(l.quad),
                    source: BlockSource::Ocr,
                    confidence: Some(l.score),
                    ..Default::default()
                }
            }).collect();
            // keep_raster_pages：与 OCR 消费同一渲染图，编码 PNG 挂页
            let page_image = if opts.keep_raster_pages {
                Some(encode_page_png(&img)?)
            } else {
                None
            };
            return Ok(RawPage {
                name: Some(p.to_string()),
                items,
                images: page_image.into_iter().collect(),
                coord_units: Some(CoordUnits::Px { dpi: opts.dpi as f32 }),
                ..Default::default()
            });
        }

        // ---- 文字层页：懒提取 → 页内分治 → 组装 ----
        if self.text_cache.is_none() {
            self.text_cache = Some(extract_text_layer(path, &self.text_pages, self.page_count)?);
        }
        let (lines_by_page, imgs_by_page) = self.text_cache.as_mut().unwrap();
        let idx = p as usize - 1;
        let mut items = std::mem::take(&mut lines_by_page[idx]);
        let mut dims: Option<(f32, f32)> = None;
        // M4 页内分治（实验特性 intra_page，仅 Auto 模式）：本页未被文字覆盖
        // 的大图区做整页渲染 + 分区域 OCR，OCR 行与文字层行按阅读序并回同一
        // 页（coord_units 统一 Pt）。有引擎才执行；无引擎时判定为真也不失败，
        // 仅记告警。/Rotate≠0 页本轮不判旋转（模块头契约已注明）。
        if opts.intra_page && opts.mode == OcrMode::Auto {
            let page_imgs: &[pdf_inspector::TextItem] =
                imgs_by_page.get(idx).map(Vec::as_slice).unwrap_or(&[]);
            match opts.engine.as_ref() {
                // 无引擎降级：分治判定为真也不报错（任务书 §6）
                None => {
                    if needs_intra_page_split(&items, page_imgs) {
                        self.warnings.push(format!("页 {p} 检测到未覆盖大图区，未 OCR（无引擎）"));
                    }
                }
                Some(engine) => {
                    let targets = intra_ocr_targets(&items, page_imgs);
                    if !targets.is_empty() {
                        // 整页渲染单页（复用已解析的 hayro PDF；失败致命）
                        let pdf = match self.hayro_pdf.as_ref() {
                            Some(pdf) => pdf,
                            None => {
                                self.hayro_pdf = Some(open_hayro_pdf(path)?);
                                self.hayro_pdf.as_ref().expect("just initialized")
                            }
                        };
                        let page_img = render_pages_from_pdf(pdf, p, p, opts.dpi)?.into_iter().next();
                        if let Some(page_img) = page_img {
                            // 由渲染图尺寸反推页面 pt 尺寸（pdf-inspector 公开
                            // API 不暴露页框大小；混合页 items 坐标统一 Pt，
                            // 顺手填 RawPage.width/height）
                            let h_pt = page_img.height() as f32 * 72.0 / opts.dpi as f32;
                            let w_pt = page_img.width() as f32 * 72.0 / opts.dpi as f32;
                            let mut ocr_items = Vec::new();
                            for t in &targets {
                                let rect =
                                    Rect { x0: t.x, y0: t.y, x1: t.x + t.width, y1: t.y + t.height };
                                match crop_and_ocr_region(&page_img, rect, opts.dpi, h_pt, engine.as_ref()) {
                                    Ok(mut its) => ocr_items.append(&mut its),
                                    Err(e) => self.warnings.push(format!("页 {p} 大图区 OCR 失败：{e}")),
                                }
                            }
                            items = merge_by_reading_order(items, ocr_items);
                            dims = Some((w_pt, h_pt));
                        }
                    }
                }
            }
        }
        Ok(RawPage {
            name: Some(p.to_string()),
            items,
            coord_units: Some(CoordUnits::Pt),
            // 混合分治页：整页渲染反推的页面 pt 尺寸（其余页维持 None）
            width: dims.map(|d| d.0),
            height: dims.map(|d| d.1),
            ..Default::default()
        })
    }
}

/// 文字层懒提取：一次性提取全部文字页（pdf-inspector 批量 API，一次调用
/// 全量缓存），行分组后按页分箱；Image 占位（pdf-inspector 已给真实页框
/// 几何：PDF pt、左下原点，y = 图框下缘）单独收集，供 M4 页内分治判定与
/// 区域裁剪；其余进常规行分组（text_line_to_item 里的 Image 过滤保留作
/// 防御）。返回 (每页 TextLayer 行 items, 全部 Image 占位)。
///
/// 提取语义与旧"先全算"路径完全一致——懒式只挪动调用时机，不改提取行为。
fn extract_text_layer(
    path: &Path,
    text_pages: &HashSet<u32>,
    page_count: u32,
) -> Result<TextLayerCache> {
    let mut lines_by_page: Vec<Vec<RawTextItem>> = vec![Vec::new(); page_count as usize];
    let mut imgs_by_page: Vec<Vec<pdf_inspector::TextItem>> = vec![Vec::new(); page_count as usize];
    if text_pages.is_empty() {
        return Ok((lines_by_page, imgs_by_page));
    }
    let items_by_page = pdf_inspector::extract_text_with_positions_pages(path, Some(text_pages))
        .map_err(|e| DocError {
            code: ErrorCode::Corrupt,
            message: format!("文字层提取失败（{}）：{e}", path.display()),
            attempts: vec![],
        })?;
    let mut plain_items: Vec<pdf_inspector::TextItem> = Vec::new();
    for it in items_by_page {
        if matches!(it.item_type, ItemType::Image) {
            if let Some(bucket) = it.page.checked_sub(1).and_then(|i| imgs_by_page.get_mut(i as usize)) {
                bucket.push(it);
            }
        } else {
            plain_items.push(it);
        }
    }
    for line in group_into_lines_preserving_all_text(plain_items) {
        if let Some(item) = text_line_to_item(&line) {
            lines_by_page[line.page as usize - 1].push(item);
        }
    }
    Ok((lines_by_page, imgs_by_page))
}

/// 页面分类结论：总页数 / 需渲染页 / 探测出的扫描页（Off 模式仅用于告警）。
struct Classification {
    page_count: u32,
    /// 实际走渲染+OCR 的页（Off 模式恒空）。
    raster: HashSet<u32>,
    /// 分类器判定"需要 OCR"的页（告警与 needs_ocr 标记用）。
    scan_detected: Vec<u32>,
}

/// 页面分类：一次 `ScanStrategy::Full` 逐页扫描，按模式推导渲染集合。
fn classify(path: &Path, mode: OcrMode) -> Result<Classification> {
    // Full 逐页扫描：Sample(8) 对"图封面+文字正文"型文档会误判，且页级
    // 路由需要全量 per-page 结论（rumi 实践同此）
    let info = pdf_inspector::detect_pdf_type_with_config(
        path,
        DetectionConfig { strategy: ScanStrategy::Full, ..Default::default() },
    )
    .map_err(|e| DocError {
        code: ErrorCode::Corrupt,
        message: format!("PDF 分类失败（{}）：{e}", path.display()),
        attempts: vec![],
    })?;
    let page_count = info.page_count;
    let scan_detected: Vec<u32> = info.pages_needing_ocr.clone();
    let raster = match mode {
        OcrMode::On => (1..=page_count).collect(),
        OcrMode::Auto => scan_detected.iter().copied().collect(),
        OcrMode::Off => HashSet::new(),
    };
    Ok(Classification { page_count, raster, scan_detected })
}

/// 文字层行 → RawTextItem（TextLayer）。
///
/// bbox = 成员 item 框（x 左缘 / y 底缘 / 宽 / em 高）的并集；只有文本非空
/// 且非图像占位的 item 参与并集。空文本行丢弃。坐标保持 pdf-inspector 原系
/// （PDF 点、左下原点），confidence 恒 None（文字层零识别，1.0 由消费者按需补）。
fn text_line_to_item(line: &pdf_inspector::extractor::TextLine) -> Option<RawTextItem> {
    let text = line.text();
    if text.trim().is_empty() {
        return None;
    }
    let mut x0 = f32::MAX;
    let mut x1 = f32::NEG_INFINITY;
    let mut y0 = f32::MAX;
    let mut y1 = f32::NEG_INFINITY;
    for it in &line.items {
        if it.text.trim().is_empty() || matches!(it.item_type, ItemType::Image) {
            continue;
        }
        x0 = x0.min(it.x);
        x1 = x1.max(it.x + it.width);
        y0 = y0.min(it.y);
        y1 = y1.max(it.y + it.height);
    }
    if x0 > x1 {
        return None;
    }
    Some(RawTextItem {
        text,
        bbox: Some(Rect { x0, y0, x1, y1 }),
        source: BlockSource::TextLayer,
        ..Default::default()
    })
}

// ---------------------------------------------------------------------------
// M4 页内混合路由：文字层页大图区判定 + 区域裁剪 OCR + 阅读序合并
// ---------------------------------------------------------------------------

/// 大图判定下限：面积 ≥ 96_000 pt²（≈ 0.2 × A4 页面 595×842）。
const INTRA_BIG_IMAGE_MIN_AREA: f32 = 96_000.0;
/// 大图判定下限：高 ≥ 60 pt（排除横幅/装饰条）。
const INTRA_BIG_IMAGE_MIN_HEIGHT: f32 = 60.0;
/// 文字行与图重叠超图面积此比例即视为"文字层已覆盖"，不再对该图 OCR（防双份）。
const INTRA_TEXT_COVER_RATIO: f32 = 0.3;

/// 页内分治判定：文字层页里是否存在"未被文字覆盖的大图区"需要区域 OCR。
///
/// 设计依据：文字行 < 3 的页直接判否——文字太少的页本就该由页级路由抓去
/// 整页 OCR，页内分治不越权（防重复路径）。
fn needs_intra_page_split(
    text_items: &[RawTextItem],
    img_items: &[pdf_inspector::TextItem],
) -> bool {
    !intra_ocr_targets(text_items, img_items).is_empty()
}

/// 分治目标集：大图占位中**没有**任一文字行 bbox 与图 bbox 重叠超图面积
/// [`INTRA_TEXT_COVER_RATIO`] 的那些（`needs_intra_page_split` 的数据面，
/// parse_pdf 复用同一份目标做裁剪，保证判定与执行一致）。
fn intra_ocr_targets<'a>(
    text_items: &[RawTextItem],
    img_items: &'a [pdf_inspector::TextItem],
) -> Vec<&'a pdf_inspector::TextItem> {
    if text_items.len() < 3 {
        return Vec::new();
    }
    let mut targets = Vec::new();
    for img in img_items.iter().filter(|it| {
        it.width * it.height >= INTRA_BIG_IMAGE_MIN_AREA
            && it.height >= INTRA_BIG_IMAGE_MIN_HEIGHT
    }) {
        let img_rect = Rect { x0: img.x, y0: img.y, x1: img.x + img.width, y1: img.y + img.height };
        let img_area = img.width * img.height;
        let covered = text_items.iter().any(|line| match line.bbox {
            Some(b) => bbox_overlap_area(&b, &img_rect) > img_area * INTRA_TEXT_COVER_RATIO,
            None => false,
        });
        if !covered {
            targets.push(img);
        }
    }
    targets
}

/// 两轴对齐矩形重叠面积（不相交为 0；坐标语义由调用方保证同系）。
fn bbox_overlap_area(a: &Rect, b: &Rect) -> f32 {
    let w = (a.x1.min(b.x1) - a.x0.max(b.x0)).max(0.0);
    let h = (a.y1.min(b.y1) - a.y0.max(b.y0)).max(0.0);
    w * h
}

/// 页内分治：整页渲染图上裁出 pt 矩形区域交 OCR，识别行坐标换算回整页 PDF 点。
///
/// 设计依据：混合页统一 Pt 坐标（文字层零损耗），OCR 行由渲染像素精确缩放
/// 翻转（x_pt = px·72/dpi；y_pt = h_pt − px·72/dpi，±1px 取整误差）；裁剪区
/// 两边 < 8px 视为无内容返回空；引擎错误原样上抛（调用方降级为告警）。
fn crop_and_ocr_region(
    page_img: &image::RgbaImage,
    rect_pt: Rect,
    dpi: u32,
    h_pt: f32,
    engine: &dyn OcrEngine,
) -> std::result::Result<Vec<RawTextItem>, String> {
    let to_px = dpi as f32 / 72.0;
    // pt（左下原点）→ px（左上原点）：rect 上缘 = h_pt − y1_pt
    let x_px = rect_pt.x0 * to_px;
    let y_px = (h_pt - rect_pt.y1) * to_px;
    let w_px = (rect_pt.x1 - rect_pt.x0) * to_px;
    let h_px = (rect_pt.y1 - rect_pt.y0) * to_px;
    // clamp 到整页图边界；取整后 <8px 的碎片不进引擎（装饰噪声）
    let (iw, ih) = (page_img.width(), page_img.height());
    let ix0 = (x_px.floor().max(0.0) as u32).min(iw);
    let iy0 = (y_px.floor().max(0.0) as u32).min(ih);
    let ix1 = ((x_px + w_px).ceil().max(0.0) as u32).min(iw);
    let iy1 = ((y_px + h_px).ceil().max(0.0) as u32).min(ih);
    if ix1 <= ix0 || iy1 <= iy0 || ix1 - ix0 < 8 || iy1 - iy0 < 8 {
        return Ok(Vec::new());
    }
    let crop = image::imageops::crop_imm(page_img, ix0, iy0, ix1 - ix0, iy1 - iy0).to_image();
    let lines = engine.recognize(&crop)?;
    let to_pt = 72.0 / dpi as f32;
    Ok(lines
        .into_iter()
        .map(|l| {
            let r = l.axis_rect(); // 裁剪图局部 px（左上原点）
            // 局部 px + 裁剪偏移 → 整页 px → 整页 pt（y 翻转：像素上缘 = PDF 大 y）
            let px_x0 = ix0 as f32 + r.x0;
            let px_x1 = ix0 as f32 + r.x1;
            let px_top = iy0 as f32 + r.y0;
            let px_bottom = iy0 as f32 + r.y1;
            // quad 恒 None（缺省）：l.quad 在裁剪图局部 px 系（左上原点），
            // 直通会与混合页统一 Pt 的 Page.coord_units 语义冲突；旋转保真
            // 四点框只在页级路由的扫描页直通（页坐标系即渲染图坐标系）。
            RawTextItem {
                text: l.text,
                bbox: Some(Rect {
                    x0: px_x0 * to_pt,
                    y0: h_pt - px_bottom * to_pt, // 像素下缘 → PDF 小 y（下缘）
                    x1: px_x1 * to_pt,
                    y1: h_pt - px_top * to_pt, // 像素上缘 → PDF 大 y（上缘）
                }),
                source: BlockSource::Ocr,
                confidence: Some(l.score),
                ..Default::default()
            }
        })
        .collect())
}

/// 混合页阅读序合并：文字层 items 与 OCR items 按 bbox.y1 降序（PDF 左下
/// 原点，y1 大 = 页面上方）、同 y 按 x0 升序；无 bbox 的项排末尾（防御：
/// 正常流程两种来源都带 bbox）。设计依据：混合页统一 Pt 后两来源可直接排序。
fn merge_by_reading_order(mut a: Vec<RawTextItem>, mut b: Vec<RawTextItem>) -> Vec<RawTextItem> {
    a.append(&mut b);
    a.sort_by(|x, y| match (x.bbox, y.bbox) {
        (Some(bx), Some(by)) => by
            .y1
            .partial_cmp(&bx.y1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| bx.x0.partial_cmp(&by.x0).unwrap_or(std::cmp::Ordering::Equal)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    a
}

fn open_hayro_pdf(path: &Path) -> Result<hayro::hayro_syntax::Pdf> {
    let bytes = std::fs::read(path).map_err(io_to_docerror)?;
    hayro::hayro_syntax::Pdf::new(bytes).map_err(|e| DocError {
        code: ErrorCode::Corrupt,
        message: format!("hayro 打开 PDF 失败（{}）：{e:?}", path.display()),
        attempts: vec![],
    })
}

/// 复用已解析的 `hayro::Pdf` 渲染闭区间页（1 起始），单区间内共享 `RenderCache`。
fn render_pages_from_pdf(
    pdf: &hayro::hayro_syntax::Pdf,
    first: u32,
    last: u32,
    dpi: u32,
) -> Result<Vec<image::RgbaImage>> {
    use hayro::hayro_interpret::InterpreterSettings;
    use hayro::vello_cpu::color::palette::css::WHITE;
    use hayro::vello_cpu::peniko::ImageAlphaType;
    use hayro::{PixmapSettings, RenderCache, RenderSettings};

    const MAX_RENDER_SIDE: f32 = 16384.0;

    let pages = pdf.pages();
    if first == 0 || last < first || (last as usize) > pages.len() {
        return Err(DocError {
            code: ErrorCode::Corrupt,
            message: format!(
                "PDF 渲染页区间越界：{first}..={last}（总页数 {}）",
                pages.len()
            ),
            attempts: vec![],
        });
    }

    let base_scale = (dpi.max(1) as f32) / 72.0;
    let cache = RenderCache::new();
    let interpreter_settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();

    let mut out = Vec::with_capacity((last - first + 1) as usize);
    for page_no in first..=last {
        let page = &pages[(page_no - 1) as usize];
        let (pw, ph) = page.render_dimensions();
        let max_dim = pw.max(ph).max(1.0);
        let scale = if max_dim * base_scale > MAX_RENDER_SIDE {
            MAX_RENDER_SIDE / max_dim
        } else {
            base_scale
        };
        let pixmap_settings = PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        };
        let pixmap = hayro::render(
            page,
            &cache,
            &interpreter_settings,
            &render_settings,
            &pixmap_settings,
        );
        let w = u32::from(pixmap.width());
        let h = u32::from(pixmap.height());
        if w == 0 || h == 0 {
            return Err(DocError {
                code: ErrorCode::Corrupt,
                message: format!("hayro 渲染第 {page_no} 页尺寸为空（{w}x{h}）"),
                attempts: vec![],
            });
        }
        // 白底（opaque WHITE）合成后 alpha=255，AlphaPremultiplied 零拷贝直取缓冲。
        let raw = pixmap.take_rgba8(ImageAlphaType::AlphaPremultiplied);
        let img = image::RgbaImage::from_raw(w, h, raw).ok_or_else(|| DocError {
            code: ErrorCode::Corrupt,
            message: format!("hayro 渲染第 {page_no} 页像素缓冲长度异常（{w}x{h}）"),
            attempts: vec![],
        })?;
        out.push(img);
    }
    Ok(out)
}

/// 纯 Rust `hayro` 渲染闭区间页（1 起始），零 `pdftoppm` / `poppler-utils` 外部依赖。
#[cfg_attr(not(test), allow(dead_code))]
fn render_pages(
    path: &Path,
    first: u32,
    last: u32,
    dpi: u32,
) -> Result<Vec<image::RgbaImage>> {
    let pdf = open_hayro_pdf(path)?;
    render_pages_from_pdf(&pdf, first, last, dpi)
}

fn io_to_docerror(e: std::io::Error) -> DocError {
    DocError { code: ErrorCode::Unknown, message: format!("I/O 错误：{e}"), attempts: vec![] }
}

/// 渲染页图 → PNG 字节（`keep_raster_pages` 用：与 OCR 消费**同一渲染图**，
/// 不二次渲染）。采用 Fast + Sub 显著降低大图 PNG 编码耗时。
fn encode_page_png(img: &image::RgbaImage) -> Result<RawImage> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub)
        .write_image(img.as_raw(), img.width(), img.height(), ExtendedColorType::Rgba8)
        .map_err(|e| DocError {
            code: ErrorCode::Unknown,
            message: format!("渲染页 PNG 编码失败：{e}"),
            attempts: vec![],
        })?;
    Ok(RawImage {
        data: png,
        ext: "png".to_string(),
        px: Some((img.width(), img.height())),
        ..Default::default()
    })
}

// ---------------------------------------------------------------------------
// 文档插件：RawDoc → IR（行块透传 OCR 语义字段）
// ---------------------------------------------------------------------------

struct PdfPlugin;

impl FormatPlugin for PdfPlugin {
    fn id(&self) -> &str {
        "pdf"
    }

    fn formats(&self) -> &[&str] {
        &["pdf"]
    }

    fn default_parse_chain(&self) -> Vec<&'static str> {
        vec!["pdf-inspector"]
    }

    fn default_process_chain(&self) -> Vec<&'static str> {
        // 跨页重复块事实标记（页眉/页脚类 running 元素）：有几何的多页格式，
        // 痛点正是真实 PDF 的重复页眉被翻 N 遍；标记经 assemble 透传进 IR
        vec!["running-detect"]
    }

    fn assemble(&self, raw: &RawDoc) -> Document {
        let pages = raw
            .pages
            .iter()
            .map(|rp| {
                let blocks: Vec<Block> = rp
                    .items
                    .iter()
                    .filter(|i| !i.text.trim().is_empty())
                    .map(|i| Block {
                        kind: BlockKind::Paragraph,
                        content: i.text.clone(),
                        bbox: i.bbox,
                        quad: i.quad,
                        confidence: i.confidence,
                        source: i.source,
                        // item 级元信息透传（office 系同口径）：running-detect
                        // 的 running/region 标记由此进 IR（曾漏，见回归测试）
                        meta: i.meta.clone(),
                        ..Default::default()
                    })
                    .collect();
                let text = blocks_to_text(&blocks, "\n");
                // RawImage（plugin 层）→ Image（IR 层）：字节/框/图内 OCR 文本
                // 保留（keep_raster_pages 的渲染页图由此进 Page.images）
                let images: Vec<crate::model::Image> = rp
                    .images
                    .iter()
                    .map(|im| crate::model::Image {
                        data: im.data.clone(),
                        bbox: im.bbox,
                        ocr_text: im.ocr_text.clone(),
                        ..Default::default()
                    })
                    .collect();
                Page {
                    name: rp.name.clone(),
                    blocks,
                    text,
                    images,
                    coord_units: rp.coord_units,
                    ..Default::default()
                }
            })
            .collect();
        Document { pages, ..Default::default() }
    }

    fn assemble_into(&self, raw: RawDoc) -> Document {
        let pages = raw.pages.into_iter().map(assemble_raw_page_owned).collect();
        Document { pages, ..Default::default() }
    }
}

// ---------------------------------------------------------------------------
// 测试样例生成（金测件构造，策略参考 rumi pdf_route::sample：系统 CJK 字体
// 探测 + ttc 抽面 + 缺字形检查 + oxidize-pdf 写侧生成）
// ---------------------------------------------------------------------------

#[cfg(test)]
#[path = "pdf_tests.rs"]
mod tests;
