// 吸收自 docparser-core 0.2.1（MIT OR Apache-2.0，crates.io 存档），见 THIRD_PARTY_NOTICES.md。
// docforge 改动：仅 crate 名引用替换。
//! CSV 解析（RFC4180 语义）：双引号包裹、`""` 转义、字段内逗号/换行、CRLF。
//!
//! 对齐 Python `csv.reader` 的常用行为：空行不算一行记录。
//! 不做分隔符嗅探（`,` 固定），也不做类型推断——表格原样进 IR。

use crate::model::{Block, BlockKind, Document, Page, TableData};
use crate::plugin::{FormatPlugin, RawDoc};

/// 解析 CSV 文本为行 × 列（按字节扫描 ASCII 分隔符，UTF-8 安全且零逐字符 push）。
pub fn parse_rows(text: &str) -> Vec<Vec<String>> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    let mut prev_cols = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(len / 64);
    let mut row: Vec<String> = Vec::new();
    let mut row_touched = false;
    let mut scratch = String::new();

    while pos < len {
        let field = if bytes[pos] == b'"' {
            // 引号字段：扫描闭合引号，无转义 `""` 时直接切片；若闭合后仍有非分隔字符，
            // 按原状态机语义继续追加到字段末尾。
            row_touched = true;
            pos += 1;
            let seg_start = pos;
            let mut has_escape = false;
            let mut closed = false;
            while pos < len {
                if bytes[pos] == b'"' {
                    if pos + 1 < len && bytes[pos + 1] == b'"' {
                        if !has_escape {
                            scratch.clear();
                            has_escape = true;
                        }
                        scratch.push_str(&text[seg_start..pos]);
                        // Find next segment via dedicated loop below
                        pos += 2;
                        let mut cur_start = pos;
                        scratch.push('"');
                        while pos < len {
                            if bytes[pos] == b'"' {
                                if pos + 1 < len && bytes[pos + 1] == b'"' {
                                    scratch.push_str(&text[cur_start..pos]);
                                    scratch.push('"');
                                    pos += 2;
                                    cur_start = pos;
                                } else {
                                    scratch.push_str(&text[cur_start..pos]);
                                    pos += 1;
                                    closed = true;
                                    break;
                                }
                            } else {
                                pos += 1;
                            }
                        }
                        if !closed {
                            scratch.push_str(&text[cur_start..pos]);
                        }
                        break;
                    } else {
                        let end_quote = pos;
                        pos += 1;
                        closed = true;
                        // 闭合引号后若紧跟非分隔字符，继续吞并至分隔符/换行（对齐旧状态机）
                        let tail_start = pos;
                        while pos < len && !matches!(bytes[pos], b',' | b'\r' | b'\n') {
                            pos += 1;
                        }
                        if pos == tail_start {
                            // 常见快速路径：无转义且闭合后直接是分隔符/换行/EOF
                            scratch.clear();
                            has_escape = false;
                            // Directly return owned slice below via break handling
                            let s = text[seg_start..end_quote].to_owned();
                            row.push(s);
                            break;
                        } else {
                            scratch.clear();
                            scratch.push_str(&text[seg_start..end_quote]);
                            scratch.push_str(&text[tail_start..pos]);
                            has_escape = true;
                            break;
                        }
                    }
                }
                pos += 1;
            }
            if has_escape {
                if closed {
                    let tail_start = pos;
                    while pos < len && !matches!(bytes[pos], b',' | b'\r' | b'\n') {
                        pos += 1;
                    }
                    if pos > tail_start {
                        scratch.push_str(&text[tail_start..pos]);
                    }
                }
                row.push(std::mem::take(&mut scratch));
            } else if !closed {
                row.push(text[seg_start..pos].to_owned());
            }
            true
        } else {
            // 非引号字段：直接扫描至 `,` / `\r` / `\n` / EOF 并一次性切片。
            let start = pos;
            while pos < len && !matches!(bytes[pos], b',' | b'\r' | b'\n') {
                pos += 1;
            }
            if pos > start {
                row_touched = true;
            }
            row.push(text[start..pos].to_owned());
            false
        };
        let _ = field;

        if pos < len {
            match bytes[pos] {
                b',' => {
                    pos += 1;
                    row_touched = true;
                    // 行尾逗号后立即遇到换行/EOF 时补空末列（对齐旧状态机）
                    if pos == len {
                        row.push(String::new());
                    }
                }
                b'\r' => {
                    pos += 1;
                    if pos < len && bytes[pos] == b'\n' {
                        pos += 1;
                    }
                    push_row(&mut rows, &mut row, &mut row_touched, &mut prev_cols);
                }
                b'\n' => {
                    pos += 1;
                    push_row(&mut rows, &mut row, &mut row_touched, &mut prev_cols);
                }
                _ => {}
            }
        }
    }
    if row_touched || !row.is_empty() {
        let empty = row.len() == 1 && row[0].is_empty();
        if row_touched || !empty {
            rows.push(row);
        }
    }
    rows
}

/// 收行：丢弃整行为空的记录（对齐 `csv.reader` 对空行的处理）。
fn push_row(
    rows: &mut Vec<Vec<String>>,
    row: &mut Vec<String>,
    row_touched: &mut bool,
    prev_cols: &mut usize,
) {
    let empty = row.len() == 1 && row[0].is_empty();
    if !empty {
        let cols = row.len();
        if cols > *prev_cols {
            *prev_cols = cols;
        }
        rows.push(std::mem::replace(row, Vec::with_capacity(*prev_cols)));
    } else {
        row.clear();
    }
    *row_touched = false;
}

/// csv 插件：一页一个表格块。
pub struct CsvPlugin;

fn assemble_rows(rows: Vec<Vec<String>>) -> Document {
    let total_cap: usize = rows
        .iter()
        .map(|r| r.iter().map(|c| c.len()).sum::<usize>() + r.len())
        .sum();
    let mut text = String::with_capacity(total_cap);
    for (ri, r) in rows.iter().enumerate() {
        if ri > 0 {
            text.push('\n');
        }
        for (ci, c) in r.iter().enumerate() {
            if ci > 0 {
                text.push(',');
            }
            text.push_str(c);
        }
    }
    let blocks = if rows.is_empty() {
        vec![]
    } else {
        vec![Block {
            kind: BlockKind::Table,
            content: rows[0].join(" | "),
            table: Some(TableData {
                rows,
                ..Default::default()
            }),
            ..Default::default()
        }]
    };
    Document {
        pages: vec![Page {
            blocks,
            text,
            ..Default::default()
        }],
        ..Default::default()
    }
}

impl FormatPlugin for CsvPlugin {
    fn id(&self) -> &str {
        "csv"
    }
    fn formats(&self) -> &[&str] {
        &["csv"]
    }
    fn default_parse_chain(&self) -> Vec<&'static str> {
        vec!["text.read.csv"]
    }
    fn default_process_chain(&self) -> Vec<&'static str> {
        vec![]
    }
    fn assemble(&self, raw: &RawDoc) -> Document {
        let rows: Vec<Vec<String>> = raw
            .pages
            .first()
            .and_then(|p| p.tables.first().cloned())
            .unwrap_or_default();
        assemble_rows(rows)
    }
    fn assemble_into(&self, mut raw: RawDoc) -> Document {
        let rows: Vec<Vec<String>> = raw
            .pages
            .first_mut()
            .and_then(|p| p.tables.first_mut())
            .map(std::mem::take)
            .unwrap_or_default();
        assemble_rows(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_rows() {
        assert_eq!(
            parse_rows("a,b\n1,2\n"),
            vec![vec!["a", "b"], vec!["1", "2"]]
        );
    }

    #[test]
    fn quoted_field_with_comma_and_newline() {
        let rows = parse_rows("name,note\n\"张,三\",\"第一行\n第二行\"\n");
        assert_eq!(rows[1][0], "张,三");
        assert_eq!(rows[1][1], "第一行\n第二行");
    }

    #[test]
    fn escaped_quotes_and_crlf() {
        let rows = parse_rows("a,\"say \"\"hi\"\"\"\r\nb,c\r\n");
        assert_eq!(rows[0], vec!["a", "say \"hi\""]);
        assert_eq!(rows[1], vec!["b", "c"]);
    }

    #[test]
    fn blank_lines_are_skipped() {
        assert_eq!(parse_rows("a\n\nb\n"), vec![vec!["a"], vec!["b"]]);
    }

    #[test]
    fn empty_input_is_empty() {
        assert!(parse_rows("").is_empty());
    }

    #[test]
    fn plugin_emits_table_block() {
        let raw = RawDoc {
            pages: vec![crate::plugin::RawPage {
                tables: vec![vec![
                    vec!["h1".into(), "h2".into()],
                    vec!["1".into(), "2".into()],
                ]],
                ..Default::default()
            }],
            ..Default::default()
        };
        let doc = CsvPlugin.assemble(&raw);
        assert_eq!(doc.pages[0].blocks.len(), 1);
        assert_eq!(doc.pages[0].blocks[0].kind, BlockKind::Table);
        assert_eq!(doc.pages[0].text, "h1,h2\n1,2");
    }
}
