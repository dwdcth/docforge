use super::*;
use crate::model::{Block, BlockKind, Document, Page};

fn list(ordered: bool, content: &str) -> Block {
    Block {
        kind: BlockKind::List,
        content: content.to_string(),
        ordered: Some(ordered),
        ..Default::default()
    }
}

fn heading(t: &str) -> Block {
    Block {
        kind: BlockKind::Heading,
        content: t.to_string(),
        level: Some(1),
        ..Default::default()
    }
}

fn para(t: &str) -> Block {
    Block {
        kind: BlockKind::Paragraph,
        content: t.to_string(),
        ..Default::default()
    }
}

#[test]
fn adjacent_lists_merge_same_kind_only() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                Block {
                    kind: BlockKind::Heading,
                    content: "T".into(),
                    level: Some(2),
                    ..Default::default()
                },
                list(false, "a"),
                list(false, "b"),
                list(true, "x"),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let md = to_markdown(&doc);
    assert_eq!(md, "## T\n\n- a\n- b\n\n1. x");
}

#[test]
fn table_rendered_as_markdown() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![Block {
                kind: BlockKind::Table,
                table: Some(crate::model::TableData {
                    rows: vec![vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]],
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(to_markdown(&doc), "| a | b |\n| --- | --- |\n| 1 | 2 |");
}

#[test]
fn image_block_renders_placeholder() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                Block { kind: BlockKind::Image, ..Default::default() },
                Block {
                    kind: BlockKind::Image,
                    content: "图内文字".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let md = to_markdown(&doc);
    assert!(md.contains("[image]\n\n[image] 图内文字"), "{md}");
}

#[test]
fn translation_units_carry_chapter_context() {
    use crate::model::{BlockKind::*, BlockSource};
    let heading = |t: &str| Block {
        kind: Heading,
        content: t.into(),
        level: Some(1),
        ..Default::default()
    };
    let para = |t: &str| Block {
        kind: Paragraph,
        content: t.into(),
        ..Default::default()
    };
    let doc = Document {
        pages: vec![Page {
            name: Some("3".into()),
            blocks: vec![
                heading("第二章 夜行"),
                para("他提着灯走过长街。"),
                para("巷口的猫叫了一声。"),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    assert_eq!(units.len(), 3, "标题与正文都进翻译流");
    assert_eq!(units[0].id, "p3-b0");
    assert_eq!(units[0].chapter.as_deref(), Some("第二章 夜行"));
    assert_eq!(units[1].chapter.as_deref(), Some("第二章 夜行"));
    assert_eq!(units[1].page.as_deref(), Some("3"));
    assert_eq!(units[1].source, BlockSource::Native);
    assert!(!units[1].is_ocr());
}

#[test]
fn translation_units_skip_code_and_short() {
    use crate::model::BlockKind::*;
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                Block { kind: Code, content: "let x = 1;".into(), ..Default::default() },
                Block { kind: Paragraph, content: "甲".into(), ..Default::default() }, // 1 字符 < 2
                Block { kind: Paragraph, content: "正式句子。".into(), ..Default::default() },
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    assert_eq!(units.len(), 1);
    assert_eq!(units[0].text, "正式句子。");
}

// -------------------------------------------------------------------------
// 语言性谓词（防幻觉过滤的事实层，doc 注释见 has_translatable_text）
// -------------------------------------------------------------------------

/// 痛点样本全集：送引擎只会得到 "220V 电话" 式幻觉的文本，一律 false。
#[test]
fn has_translatable_text_filters_numeric_symbol_units() {
    for t in [
        "220", "220V", "1.2.3", "v2.0", "±5%", "-10 to 50 C", "50 Hz", "5V2A",
        "2024-01-01", "10:30", "#FF00AA", "A1", "x", "±5%℃", "", "   ",
    ] {
        assert!(!has_translatable_text(t), "{t:?} 应判 false");
    }
}

/// 自然语言一律 true；短代码词（mod/err）也 true——宁多送不漏翻
///（漏翻=永远不翻，多送=最坏一次幻觉且消费者可再过滤）。
#[test]
fn has_translatable_text_passes_natural_language() {
    for t in [
        "你好", "第2章", "hello world", "Version 2 released", "UTF-8 编码",
        "OK 了", "额定电压与频率", "mod",
    ] {
        assert!(has_translatable_text(t), "{t:?} 应判 true");
    }
}

/// 单元照发（锚点契约不动）+ 方法委托：纯数字格仍是翻译单元，
/// 消费者按谓词过滤**送译清单**——回写侧"未命中 = 原样"天然组合。
#[test]
fn units_still_emitted_for_numeric_text_with_predicate_available() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![Block {
                kind: BlockKind::Table,
                table: Some(crate::model::TableData {
                    rows: vec![vec!["参数".into(), "220V".into()]],
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    assert_eq!(units.len(), 2, "纯数字格照发单元（锚点契约不动）");
    assert!(units[0].has_translatable_text(), "「参数」是自然语言");
    assert!(!units[1].has_translatable_text(), "「220V」由消费者过滤送译");
}

/// running（跨页重复页眉/页脚类）块：单元照发（`running = true` 供消费
/// 者过滤），但 Markdown 附录与 writeback::appendix 同口径默认不收——
/// 页眉译 N 遍灌满附录正是 running 检测的痛点场景。
#[test]
fn running_blocks_emit_units_but_skip_markdown_appendix() {
    let mut meta = std::collections::BTreeMap::new();
    meta.insert("running".to_string(), true.into());
    let running = Block {
        kind: BlockKind::Paragraph,
        content: "技术白皮书 V3".into(),
        meta,
        ..Default::default()
    };
    let doc = Document {
        pages: vec![Page {
            blocks: vec![running, para("正文一段。")],
            ..Default::default()
        }],
        ..Default::default()
    };
    // 单元照发：running 单元仍在流里（锚点契约不动），带事实标志
    let units = to_translation_units(&doc);
    assert_eq!(units.len(), 2);
    assert!(units[0].running, "页眉类块带 running 标志");
    assert!(!units[1].running);

    // 附录只收正文：页眉译文不进（与 to_appendix_pages 同口径）
    let translated = vec![
        ("p0-b0".to_string(), "Technical Whitepaper V3".to_string()).into(),
        ("p0-b1".to_string(), "Body paragraph.".to_string()).into(),
    ];
    let md = to_bilingual_markdown_with(&doc, &translated, BiStrategy::OriginalPlusAppendix);
    assert!(md.contains("# 译文"), "有命中译文，附录存在");
    assert!(
        !md.contains("Technical Whitepaper V3"),
        "running 单元的译文不进附录"
    );
    assert!(md.contains("Body paragraph."), "正文单元照收");
}

// -------------------------------------------------------------------------
// 表格进翻译流（提案 §3）：Table 块按单元格展开
// -------------------------------------------------------------------------

/// 带行列结构与表头行数的 Table 块（测试构造件）。
fn table(rows: &[&[&str]], header_rows: usize) -> Block {
    Block {
        kind: BlockKind::Table,
        table: Some(crate::model::TableData {
            rows: rows
                .iter()
                .map(|r| r.iter().map(|s| s.to_string()).collect())
                .collect(),
            header_rows,
        }),
        ..Default::default()
    }
}

/// 单元展开：混合文档（段落 + header_rows=1 的 3×3 表）——单元数、
/// id 形态（`p0-b2-r0c0`…）、header 标志（首行 true 其余 false）、
/// 单字符格与空格格口径、min_chars 只约束段落类。
#[test]
fn table_units_expand_by_cell() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                heading("附录 参数表"),   // b0：章节上下文
                para("如下表。"),         // b1：4 字符，默认口径进流、min_chars=5 被滤
                table(                    // b2：3×3，表头 1 行，r2c0 为空格
                    &[&["名称", "单位", "默认"], &["电压", "V", "是"], &["", "A", "电流"]],
                    1,
                ),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    // 2 个段落类单元 + 8 个非空格（3×3 减 1 个空格格）
    assert_eq!(units.len(), 2 + 8);
    // id 形态：块锚点与单元格锚点同流且不冲突（`p0-b2` 与 `p0-b2-r0c0`
    // 字符串不同）；空格格 r2c0 不发单元
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        [
            "p0-b0",
            "p0-b1",
            "p0-b2-r0c0",
            "p0-b2-r0c1",
            "p0-b2-r0c2",
            "p0-b2-r1c0",
            "p0-b2-r1c1",
            "p0-b2-r1c2",
            "p0-b2-r2c1",
            "p0-b2-r2c2",
        ]
    );
    // header 标志：行号 < header_rows(1) → 首行 true、其余行 false；
    // 段落类单元恒 false
    assert!(
        units.iter().all(|u| match u.id.as_str() {
            "p0-b2-r0c0" | "p0-b2-r0c1" | "p0-b2-r0c2" => u.header,
            _ => !u.header,
        }),
        "首行格 header=true，其余单元 header=false"
    );
    // 格阈值恒 1：单字符格 "V"/"A"/"是" 在默认 min_chars=2 下仍进流
    for (id, text) in [("p0-b2-r1c1", "V"), ("p0-b2-r1c2", "是"), ("p0-b2-r2c1", "A")] {
        let u = units.iter().find(|u| u.id == id).unwrap();
        assert_eq!(u.text, text, "单字符格 {text} 不受 min_chars 洗刷");
    }
    // min_chars 只约束段落类：min_chars=5 时 4 字符段落被滤，8 个格照收
    let units5 = to_translation_units_with(&doc, 5);
    assert_eq!(units5.iter().filter(|u| u.kind == BlockKind::Table).count(), 8);
    assert!(!units5.iter().any(|u| u.id == "p0-b1"), "段落按 min_chars=5 过滤");
    // 单元字段承自所在块；章节上下文继承所在位置
    let cell = units.iter().find(|u| u.id == "p0-b2-r1c0").unwrap();
    assert_eq!(cell.kind, BlockKind::Table);
    assert_eq!(cell.text, "电压");
    assert_eq!(cell.chapter.as_deref(), Some("附录 参数表"));
    assert_eq!(cell.page.as_deref(), Some("0"));
}

/// 无 rows 结构的 Table 块防御性跳过（块级 content 只是表头摘要，不发单元）。
#[test]
fn table_block_without_data_stays_out() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![Block {
                kind: BlockKind::Table,
                content: "参数速览（表头摘要）".into(),
                ..Default::default()
            }],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(to_translation_units(&doc).is_empty());
}

// -------------------------------------------------------------------------
// 跨页重复（running）单元：`Block.meta["running"]` 的事实复制
//（检测侧见 plugins::running_detect；此处只验 emit 层的复制与继承）
// -------------------------------------------------------------------------

/// 段落单元承所在块的 running 标志；未标记文档零变化（running 恒 false）。
#[test]
fn units_carry_running_flag() {
    let mut marked = para("季度运营报告");
    marked
        .meta
        .insert("running".into(), crate::model::MetaValue::Bool(true));
    marked
        .meta
        .insert("region".into(), "header".into());
    let doc = Document {
        pages: vec![Page {
            blocks: vec![marked, para("正文一段。")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    assert_eq!(units.len(), 2);
    assert!(units[0].running, "标记块的单元 running=true");
    assert!(!units[1].running, "未标记块的单元 running=false");
    // region 是检测侧细标，单元层不复制（running 单元文本键可自行归并）
    assert_eq!(units[0].text, "季度运营报告");

    // 零变化回归：不带任何 meta 的普通文档 running 恒 false
    let plain = to_translation_units(&Document {
        pages: vec![Page { blocks: vec![para("正文一段。")], ..Default::default() }],
        ..Default::default()
    });
    assert!(plain.iter().all(|u| !u.running));
}

/// 格单元继承所在块的 running 标志（表格自身跨页重复罕见，继承无害）。
#[test]
fn table_cell_units_inherit_running() {
    let mut marked_table = table(&[&["表头甲", "表头乙"], &["格一", "格二"]], 1);
    marked_table
        .meta
        .insert("running".into(), crate::model::MetaValue::Bool(true));
    let doc = Document {
        pages: vec![Page { blocks: vec![marked_table], ..Default::default() }],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    assert_eq!(units.len(), 4);
    assert!(units.iter().all(|u| u.running), "全部格单元继承块级 running");
    // 既有标志不串位：header 语义独立并存
    assert!(units.iter().take(2).all(|u| u.header) && units.iter().skip(2).all(|u| !u.header));
}

/// 仅译文：表格全命中格替换为译文，网格结构（行数/列数/分隔行）不变。
#[test]
fn bilingual_table_translation_only() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![table(&[&["表头甲", "表头乙"], &["格一", "格二"]], 0)],
            ..Default::default()
        }],
        ..Default::default()
    };
    let translated: Vec<TranslationPair> = to_translation_units(&doc)
        .iter()
        .map(|u| (u.id.clone(), format!("译{}", u.text)).into())
        .collect();
    let md = to_bilingual_markdown_with(&doc, &translated, BiStrategy::TranslationOnly);
    assert_eq!(md, "| 译表头甲 | 译表头乙 |\n| --- | --- |\n| 译格一 | 译格二 |");
    assert!(!md.contains("| 格一 |"), "原格文本被替换（译格是另一格值）");
}

/// 原/译对照：格内 `原文<br>译文`（Markdown 表格内换行本就用 `<br>`）。
#[test]
fn bilingual_table_inline_br() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![table(&[&["表头甲", "表头乙"], &["格一", "格二"]], 0)],
            ..Default::default()
        }],
        ..Default::default()
    };
    let translated: Vec<TranslationPair> = to_translation_units(&doc)
        .iter()
        .map(|u| (u.id.clone(), format!("译{}", u.text)).into())
        .collect();
    assert_eq!(
        to_bilingual_markdown(&doc, &translated),
        "| 表头甲<br>译表头甲 | 表头乙<br>译表头乙 |\n| --- | --- |\n| 格一<br>译格一 | 格二<br>译格二 |"
    );
}

/// 原文+附录：表格单元不进附录，正文表格原样渲染（原文格保留）。
#[test]
fn bilingual_table_appendix_excludes_cells() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![para("正文一段。"), table(&[&["表头甲", "表头乙"], &["格一", "格二"]], 0)],
            ..Default::default()
        }],
        ..Default::default()
    };
    let translated: Vec<TranslationPair> = to_translation_units(&doc)
        .iter()
        .map(|u| (u.id.clone(), format!("译{}", u.text)).into())
        .collect();
    let md = to_bilingual_markdown_with(&doc, &translated, BiStrategy::OriginalPlusAppendix);
    // 正文 = to_markdown 原样（表格原文保留）；附录只收段落类译文
    assert_eq!(
        md,
        format!(
            "{}\n\n---\n\n# 译文\n\n## （无章节）\n\n译正文一段。",
            to_markdown(&doc)
        )
    );
    assert!(md.contains("| 表头甲 | 表头乙 |"), "正文表格原样");
    assert!(!md.contains("译表头甲") && !md.contains("译格一"), "格译文不进附录");
}

/// 无任何命中格的表格：输出与 to_markdown 的表格渲染逐字节一致（回归保护）。
#[test]
fn bilingual_table_without_hits_unchanged() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![para("正文一段。"), table(&[&["表头甲", "表头乙"], &["格一", "格二"]], 0)],
            ..Default::default()
        }],
        ..Default::default()
    };
    // 只命中段落，表格格全部未命中（默认 BilingualInline：段内对照）
    let translated = vec![("p0-b0".to_string(), "译正文一段。".to_string()).into()];
    let md = to_bilingual_markdown(&doc, &translated);
    assert_eq!(
        md,
        format!("正文一段。\n译正文一段。\n\n{}", to_markdown(&doc).split("\n\n").last().unwrap())
    );
}

/// 竖线转义：原格与译格里的裸 `|` 一律渲染为 `\|`（否则撕裂表格结构）；
/// to_markdown 的原文渲染同口径修正。
#[test]
fn table_cell_pipe_escaped() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![table(&[&["a|b", "c"], &["d", "e"]], 0)],
            ..Default::default()
        }],
        ..Default::default()
    };
    // 原文渲染：原格转义
    assert_eq!(
        to_markdown(&doc),
        "| a\\|b | c |\n| --- | --- |\n| d | e |"
    );
    // 仅译文：译格 r0c1 含竖线 → 转义后注入
    let translated = vec![("p0-b0-r0c1".to_string(), "x|y".to_string()).into()];
    let md = to_bilingual_markdown_with(&doc, &translated, BiStrategy::TranslationOnly);
    assert_eq!(md, "| a\\|b | x\\|y |\n| --- | --- |\n| d | e |");
    // 对照形态：译文中竖线同样转义
    let md_inline = to_bilingual_markdown(&doc, &translated);
    assert!(md_inline.contains("c<br>x\\|y"), "{md_inline}");
}

/// 往返闭环：提取侧发出的全部 id（译文 = 单元文本加前缀）喂入仅译文
/// 回写——段落与表格格全替换，Heading 保持层级，网格结构不变。
#[test]
fn roundtrip_translation_only_full_feed() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                heading("数据字典"),
                para("字段说明如下。"),
                table(&[&["字段", "类型"], &["id", "整数"]], 1),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    assert_eq!(units.len(), 2 + 4, "标题 + 段落 + 2×2 格");
    let translated: Vec<TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("译-{}", u.text)).into())
        .collect();
    let md = to_bilingual_markdown_with(&doc, &translated, BiStrategy::TranslationOnly);
    assert_eq!(
        md,
        "# 译-数据字典\n\n译-字段说明如下。\n\n| 译-字段 | 译-类型 |\n| --- | --- |\n| 译-id | 译-整数 |"
    );
    // 原表格行不复存在（精确串等价已证明全替换；此处防「原样残留」回归）
    assert!(!md.contains("| 字段 | 类型 |"), "原表格行不应残留：{md}");
    assert!(!md.lines().any(|l| l == "数据字典" || l.starts_with("字段说明如下。")));
}

// -------------------------------------------------------------------------
// 双语回写
// -------------------------------------------------------------------------

/// 原/译同段交错：2 原块 1 译文 → 顺序 原1/译1（不空行直连）/原2。
#[test]
fn bilingual_inline_interleaves() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![para("第一段原文。"), para("第二段原文。")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let translated = vec![("p0-b0".to_string(), "第一段译文。".to_string()).into()];
    let md = to_bilingual_markdown(&doc, &translated);
    // 译文紧贴原文（对照紧凑），块与块之间仍空行分隔
    assert_eq!(md, "第一段原文。\n第一段译文。\n\n第二段原文。");
}

/// 仅译文：有译文的块文本整体替换，无译文的保留原文。
#[test]
fn translation_only_replaces() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![para("第一段原文。"), para("第二段原文。")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let translated = vec![("p0-b0".to_string(), "第一段译文。".to_string()).into()];
    let md = to_bilingual_markdown_with(&doc, &translated, BiStrategy::TranslationOnly);
    assert_eq!(md, "第一段译文。\n\n第二段原文。");
    assert!(!md.contains("第一段原文。"), "原文被译文替换，不再出现");
}

/// 原文完整 + 附录：正文与 to_markdown 一致，译文按 chapter 分组，
/// 无章节的归（无章节）。
#[test]
fn original_plus_appendix_groups_by_chapter() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                para("开篇无章节。"), // b0：首 Heading 之前 → chapter None
                heading("第一章 起"), // b1
                para("甲段原文。"),   // b2 → 第一章
                heading("第二章 承"), // b3
                para("乙段原文。"),   // b4 → 第二章
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let translated = vec![
        ("p0-b0".to_string(), "开篇译文。".to_string()).into(),
        ("p0-b2".to_string(), "甲段译文。".to_string()).into(),
        ("p0-b4".to_string(), "乙段译文。".to_string()).into(),
    ];
    let md = to_bilingual_markdown_with(&doc, &translated, BiStrategy::OriginalPlusAppendix);
    let expected = format!(
        "{}\n\n---\n\n# 译文\n\n## （无章节）\n\n开篇译文。\n\n## 第一章 起\n\n甲段译文。\n\n## 第二章 承\n\n乙段译文。",
        to_markdown(&doc)
    );
    assert_eq!(md, expected);
}

/// 未匹配的译文 id 忽略：全部未命中时输出等于纯原文 Markdown。
#[test]
fn unmatched_translation_ids_ignored() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![para("第一段原文。"), para("第二段原文。")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let translated = vec![
        ("p9-b9".to_string(), "错页译文。".to_string()).into(),
        ("p0-b99".to_string(), "错块译文。".to_string()).into(),
    ];
    assert_eq!(
        to_bilingual_markdown(&doc, &translated),
        to_markdown(&doc),
        "没有 id 命中：BilingualInline 退化为纯原文"
    );
}

/// id 与提取侧完全一致：to_translation_units 发出的每个 id 都能被回写
/// 命中——全部译文喂入后，BilingualInline 输出里每个单元都是
/// 「原文渲染 + 译文」直连成对（行数 = 单元×2 + 非单元块行数）。
#[test]
fn id_matches_extraction_side() {
    let doc = Document {
        pages: vec![
            Page {
                name: Some("7".into()),
                blocks: vec![
                    heading("标题甲"), // b0 单元
                    para("正文一句。"), // b1 单元
                    Block {
                        kind: BlockKind::Code,
                        content: "let x = 1;".into(),
                        ..Default::default()
                    }, // b2 非翻译块，原样渲染
                    para("乙"),        // b3：1 字符 < min_chars，提取侧不发锚点
                    list(false, "甲项"), // b4 单元
                    Block {
                        kind: BlockKind::Quote,
                        content: "引文一句。".into(),
                        ..Default::default()
                    }, // b5 单元
                ],
                ..Default::default()
            },
            Page {
                // 无名页 → 页序 "1"（与提取侧同口径）
                blocks: vec![para("跨页一段。")],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let units = to_translation_units(&doc);
    assert_eq!(
        units.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(),
        ["p7-b0", "p7-b1", "p7-b4", "p7-b5", "p1-b0"]
    );
    // 用提取侧发出的全部 id（译文取单元文本加前缀，逐单元可分辨）喂入回写
    let translated: Vec<TranslationPair> = units
        .iter()
        .map(|u| (u.id.clone(), format!("译-{}", u.text)).into())
        .collect();
    let md = to_bilingual_markdown(&doc, &translated); // BilingualInline
    // 全命中：每个单元的原文渲染与译文直连成对出现——漏命中即退化为
    // 原文单独成段，与期望串不符；Heading 译文保持同级标题
    assert_eq!(
        md,
        "# 标题甲\n# 译-标题甲\n\n正文一句。\n译-正文一句。\n\n```\nlet x = 1;\n```\n\n乙\n\n- 甲项\n译-甲项\n\n> 引文一句。\n译-引文一句。\n\n跨页一段。\n译-跨页一段。"
    );
    // 「块数 = 原×2」口径（按非空内容行计）：每个命中单元贡献 2 行
    //（原/译各 1），非单元块贡献原行数（Code 3 行 + 被 min_chars 滤掉的
    // 短块乙 1 行）：14 = 5×2 + 4
    assert_eq!(md.lines().filter(|l| !l.is_empty()).count(), 2 * units.len() + 4);
}

/// md 忽略 source（md 无重解析，锚点与 doc 同对象）：三元组形态带
/// 「错误源文本」不改变写入行为——回写依据与输入 doc 是同一份块序，
/// ① 提取与 ④ 回写之间不存在文件变更边界，源校验无从谈起（与
/// writeback 族「源不一致即跳过」的口径刻意相反，见金测注释）。
#[test]
fn bilingual_markdown_ignores_pair_source() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![para("第一段原文。")],
            ..Default::default()
        }],
        ..Default::default()
    };
    // (id, 源文本, 译文) 三元组：源文本故意与块文本不一致
    let pairs = vec![(
        "p0-b0".to_string(),
        "完全无关的别处文本".to_string(),
        "第一段译文。".to_string(),
    )
        .into()];
    assert_eq!(to_bilingual_markdown(&doc, &pairs), "第一段原文。\n第一段译文。");
    assert_eq!(
        to_bilingual_markdown_with(&doc, &pairs, BiStrategy::TranslationOnly),
        "第一段译文。"
    );
}

#[test]
fn rag_chunks_split_at_chapter_boundary() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                heading("第一章 夜行"),
                para("他提着灯走过长街。"),
                para("巷口的猫叫了一声。"),
                heading("第二章 晨"),
                para("天亮了。"),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    // 总字符远低于默认预算 1000，仍必须在章边界切开（规则 ①②）；
    // 标题文本随块入 text，块自包含
    let chunks = to_rag_chunks(&doc);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].id, "c0");
    assert_eq!(chunks[0].chapter.as_deref(), Some("第一章 夜行"));
    assert_eq!(
        chunks[0].text,
        "第一章 夜行\n\n他提着灯走过长街。\n\n巷口的猫叫了一声。"
    );
    assert_eq!(chunks[0].block_ids, ["p0-b0", "p0-b1", "p0-b2"]);
    assert_eq!(chunks[1].id, "c1");
    assert_eq!(chunks[1].chapter.as_deref(), Some("第二章 晨"));
    assert_eq!(chunks[1].text, "第二章 晨\n\n天亮了。");
    assert_eq!(chunks[1].block_ids, ["p0-b3", "p0-b4"]);
}

#[test]
fn rag_chunks_split_on_budget() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                heading("章"),
                para("aaaaa"),
                Block {
                    kind: BlockKind::Quote,
                    content: "bbbb".into(),
                    ..Default::default()
                },
                list(false, "cccc"),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    // 预算 15：标题(1)+para(5)+quote(4)+连接符×2 = 14 装得下，list 再入(14+2+4=20)即溢出。
    // Paragraph/Quote/List 三类正文块同口径累加
    let chunks = to_rag_chunks_with(&doc, 15);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].text, "章\n\naaaaa\n\nbbbb");
    assert_eq!(chunks[0].text.chars().count(), 14, "贪心装填：不超预算");
    assert_eq!(chunks[0].block_ids, ["p0-b0", "p0-b1", "p0-b2"]);
    // 预算切分出的续块：继承章节上下文；块文本取原文（不重渲染 Markdown）
    assert_eq!(chunks[1].chapter.as_deref(), Some("章"));
    assert_eq!(chunks[1].text, "cccc");
    assert_eq!(chunks[1].block_ids, ["p0-b3"]);
}

#[test]
fn rag_chunk_oversized_block_stays_whole() {
    let big = "甲".repeat(50);
    let doc = Document {
        pages: vec![Page {
            blocks: vec![para(&big), para("尾。")],
            ..Default::default()
        }],
        ..Default::default()
    };
    let chunks = to_rag_chunks_with(&doc, 10);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].text, big, "单块超预算不硬切，独占一个 chunk（规则 ④）");
    assert_eq!(chunks[0].text.chars().count(), 50);
    assert_eq!(chunks[0].block_ids.len(), 1);
    assert_eq!(chunks[1].text, "尾。");
}

#[test]
fn rag_chunks_exclude_code_table_image() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                para("正文。"),
                Block {
                    kind: BlockKind::Code,
                    content: "let x = 1;".into(),
                    ..Default::default()
                },
                Block {
                    kind: BlockKind::Table,
                    table: Some(crate::model::TableData {
                        rows: vec![vec!["a".into(), "b".into()]],
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                // Image 即使带 OCR 文本也按类型排除（规则 ⑤）
                Block {
                    kind: BlockKind::Image,
                    content: "图内 OCR 文本".into(),
                    ..Default::default()
                },
                para("更多正文。"),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    let chunks = to_rag_chunks(&doc);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].text, "正文。\n\n更多正文。");
    // 排除块不占 chunk，但块序号保持原文档索引（锚点不重排）
    assert_eq!(chunks[0].block_ids, ["p0-b0", "p0-b4"]);
}

#[test]
fn rag_chunks_empty_document() {
    assert!(to_rag_chunks(&Document::default()).is_empty());
    // 有页但无正文块（仅排除类型 / 空白内容）：同样无 chunk
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                Block {
                    kind: BlockKind::Code,
                    content: "fn main() {}".into(),
                    ..Default::default()
                },
                para("   "),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(to_rag_chunks(&doc).is_empty());
}

#[test]
fn rag_chunks_block_ids_trace_provenance() {
    let long = "长".repeat(30);
    let doc = Document {
        pages: vec![
            Page {
                // 无名页 → 页序 "0"（与 TranslationUnit 同口径）
                blocks: vec![heading("导论"), para("本书讨论文档解析。"), para(&long)],
                ..Default::default()
            },
            Page {
                name: Some("9".into()),
                blocks: vec![para("跨页续段。"), para("再一段。")],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let chunks = to_rag_chunks_with(&doc, 40);
    assert_eq!(
        chunks.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["c0", "c1", "c2"],
        "id 按文档序连续编号"
    );
    // c1 由预算切分产生且跨页续接：page 记起始页，chapter 跨页继承
    assert_eq!(chunks[1].page.as_deref(), Some("0"));
    assert_eq!(chunks[1].block_ids, ["p0-b2", "p9-b0"]);
    assert_eq!(chunks[1].chapter.as_deref(), Some("导论"));
    assert_eq!(chunks[2].page.as_deref(), Some("9"));
    assert_eq!(chunks[2].chapter.as_deref(), Some("导论"));

    // 溯源不变式：text 恒等于 block_ids 所指块 content 的依次连接
    let mut by_id = std::collections::HashMap::new();
    for (p_idx, page) in doc.pages.iter().enumerate() {
        let name = page.name.clone().unwrap_or_else(|| p_idx.to_string());
        for (b_idx, b) in page.blocks.iter().enumerate() {
            by_id.insert(format!("p{name}-b{b_idx}"), b.content.clone());
        }
    }
    for c in &chunks {
        let rebuilt = c
            .block_ids
            .iter()
            .map(|id| by_id[id].as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        assert_eq!(c.text, rebuilt, "chunk {}", c.id);
    }
}

#[test]
fn rag_chunks_consecutive_headings_split() {
    let doc = Document {
        pages: vec![Page {
            blocks: vec![
                heading("第一部分"),
                heading("第一章 夜行"),
                para("他提着灯走过长街。"),
            ],
            ..Default::default()
        }],
        ..Default::default()
    };
    // 规则 ② 从严：每个 Heading 都开新块——H1 独占标题块，H2 与正文同块
    let chunks = to_rag_chunks(&doc);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].text, "第一部分");
    assert_eq!(chunks[0].block_ids, ["p0-b0"]);
    assert_eq!(chunks[1].text, "第一章 夜行\n\n他提着灯走过长街。");
    assert_eq!(chunks[1].block_ids, ["p0-b1", "p0-b2"]);
}

#[test]
#[cfg(feature = "json")]
fn to_json_roundtrip() {
    let doc = Document::default();
    let s = to_json(&doc);
    let back: Document = serde_json::from_str(&s).unwrap();
    assert_eq!(back, doc);
}

/// 非 docx 格式的信物恒 None（txt 端到端）：信物只由 docx 后端在解析时
/// 发号，txt 解析/组装/单元流全链路不带——回写器按 None 落空位保守跳过。
#[test]
fn non_docx_formats_carry_no_source_token() {
    use crate::plugin::{FormatPlugin as _, ParseCapability as _};

    let dir = std::env::temp_dir().join("docforge_emit_txt_token");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plain.txt");
    std::fs::write(&path, "第一段正文。\n\n第二段正文。\n").unwrap();

    let raw = crate::plugins::text::TextParseCapability::default()
        .parse(&path)
        .unwrap();
    let doc = crate::plugins::text::TextPlugin.assemble(&raw);
    std::fs::remove_dir_all(&dir).ok();

    assert!(doc.pages[0].blocks.iter().all(|b| b.source_token.is_none()));
    let units = to_translation_units(&doc);
    assert!(!units.is_empty());
    assert!(units.iter().all(|u| u.source_token.is_none()));
}

mod gfm_tests {
    use super::super::*;
    use crate::model::{Block, MetaValue, Page, TableData};

    #[test]
    fn gfm_escapes_multiline_table_cells_and_raises_code_fence_and_renders_math_notes() {
        let doc = Document {
            pages: vec![Page {
                blocks: vec![
                    Block {
                        kind: BlockKind::Table,
                        table: Some(TableData {
                            rows: vec![
                                vec!["K".into(), "V".into()],
                                vec!["a|b".into(), "line1\nline2".into()],
                            ],
                            header_rows: 1,
                        }),
                        ..Default::default()
                    },
                    Block {
                        kind: BlockKind::Code,
                        lang: Some("md".into()),
                        content: "```rs\nfn x(){}\n```".into(),
                        ..Default::default()
                    },
                    Block {
                        kind: BlockKind::Paragraph,
                        content: "$$E = mc^2$$".into(),
                        ..Default::default()
                    },
                    Block {
                        kind: BlockKind::Note,
                        content: "页脚注释".into(),
                        meta: [("region".into(), MetaValue::Str("footnote".into()))]
                            .into_iter()
                            .collect(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let gfm = to_gfm(&doc);
        assert!(gfm.contains("| a\\|b | line1<br>line2 |"), "{gfm}");
        assert!(gfm.contains("````md\n```rs\nfn x(){}\n```\n````"), "{gfm}");
        assert!(gfm.contains("$$\nE = mc^2\n$$"), "{gfm}");
        assert!(gfm.contains("[^1]: [footnote] 页脚注释"), "{gfm}");
    }
}
