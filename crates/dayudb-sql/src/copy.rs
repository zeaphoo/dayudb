//! `COPY` 的格式编解码：文本格式与 CSV 格式。
//!
//! 服务端（协议层 CopyIn/CopyOut）与执行器（`COPY ... FROM/TO '<file>'`）共用这里的
//! 记录切分与转义规则，避免两套实现漂移。

use crate::{Error, Result};

/// `COPY` 的数据格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyFormat {
    Text,
    Csv,
}

/// `COPY` 选项（已按格式填好默认值）。
#[derive(Debug, Clone)]
pub struct CopyOptions {
    pub format: CopyFormat,
    pub delimiter: char,
    /// NULL 的文本表示；CSV 默认空串（不加引号的空字段）。
    pub null: String,
    pub header: bool,
    pub quote: char,
}

impl Default for CopyOptions {
    fn default() -> Self {
        Self {
            format: CopyFormat::Text,
            delimiter: '\t',
            null: "\\N".to_string(),
            header: false,
            quote: '"',
        }
    }
}

impl CopyOptions {
    /// CSV 默认值：`DELIMITER ','`、`NULL ''`、`QUOTE '"'`。
    #[must_use]
    pub fn csv() -> Self {
        Self {
            format: CopyFormat::Csv,
            delimiter: ',',
            null: String::new(),
            header: false,
            quote: '"',
        }
    }
}

/// 文本格式：按分隔符切分并处理 `\N`（NULL）与反斜杠转义。
#[must_use]
pub fn parse_text_line(line: &str, options: &CopyOptions) -> Vec<Option<String>> {
    line.split(options.delimiter)
        .map(|field| {
            if field == options.null {
                None
            } else {
                Some(text_unescape(field))
            }
        })
        .collect()
}

/// 文本格式输出一行（不含换行）。
#[must_use]
pub fn write_text_line(fields: &[Option<String>], options: &CopyOptions) -> String {
    fields
        .iter()
        .map(|field| match field {
            None => options.null.clone(),
            Some(text) => text_escape(text, options.delimiter),
        })
        .collect::<Vec<_>>()
        .join(&options.delimiter.to_string())
}

fn text_escape(text: &str, delimiter: char) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other if other == delimiter => {
                out.push('\\');
                out.push(other);
            }
            other => out.push(other),
        }
    }
    out
}

fn text_unescape(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// 解析 CSV 数据：支持引号内的分隔符与换行、引号转义（`""`）。
///
/// 未加引号的空字段按 `NULL` 处理；`NULL` 选项非空时，等值字段也视为 NULL。
/// 末尾没有换行的最后一条记录同样返回。
pub fn parse_csv(data: &str, options: &CopyOptions) -> Result<Vec<Vec<Option<String>>>> {
    let mut records = Vec::new();
    let mut record: Vec<Option<String>> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut field_quoted = false;
    let mut chars = data.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == options.quote {
                if chars.peek() == Some(&options.quote) {
                    chars.next();
                    field.push(options.quote);
                } else {
                    quoted = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        match ch {
            c if c == options.quote => {
                quoted = true;
                field_quoted = true;
            }
            c if c == options.delimiter => {
                record.push(finish_csv_field(&mut field, field_quoted, options));
                field_quoted = false;
            }
            '\n' => {
                record.push(finish_csv_field(&mut field, field_quoted, options));
                field_quoted = false;
                records.push(std::mem::take(&mut record));
            }
            '\r' => {
                // 兼容 CRLF。
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                record.push(finish_csv_field(&mut field, field_quoted, options));
                field_quoted = false;
                records.push(std::mem::take(&mut record));
            }
            other => field.push(other),
        }
    }
    if quoted {
        return Err(Error::sql(
            "22P04",
            "unterminated CSV quoted field in COPY data",
        ));
    }
    if !field.is_empty() || field_quoted || !record.is_empty() {
        record.push(finish_csv_field(&mut field, field_quoted, options));
        records.push(record);
    }
    Ok(records)
}

fn finish_csv_field(field: &mut String, quoted: bool, options: &CopyOptions) -> Option<String> {
    let text = std::mem::take(field);
    if !quoted && text == options.null {
        None
    } else {
        Some(text)
    }
}

/// CSV 输出一行（不含换行）；NULL 输出为 `NULL` 选项本身，不加引号。
#[must_use]
pub fn write_csv_line(fields: &[Option<String>], options: &CopyOptions) -> String {
    fields
        .iter()
        .map(|field| match field {
            None => options.null.clone(),
            Some(text) => quote_csv_field(text, options),
        })
        .collect::<Vec<_>>()
        .join(&options.delimiter.to_string())
}

fn quote_csv_field(text: &str, options: &CopyOptions) -> String {
    let needs_quote = text.is_empty()
        || text == options.null
        || text
            .chars()
            .any(|ch| ch == options.delimiter || ch == options.quote || ch == '\n' || ch == '\r');
    if !needs_quote {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push(options.quote);
    for ch in text.chars() {
        if ch == options.quote {
            out.push(options.quote);
        }
        out.push(ch);
    }
    out.push(options.quote);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_roundtrip_with_quotes_and_nulls() {
        let options = CopyOptions::csv();
        let data = "1,\"a,b\",\"say \"\"hi\"\"\"\n2,,plain\n";
        let records = parse_csv(data, &options).unwrap();
        assert_eq!(
            records,
            vec![
                vec![
                    Some("1".into()),
                    Some("a,b".into()),
                    Some("say \"hi\"".into())
                ],
                vec![Some("2".into()), None, Some("plain".into())],
            ]
        );
        let line = write_csv_line(&records[0], &options);
        assert_eq!(line, "1,\"a,b\",\"say \"\"hi\"\"\"");
        let line = write_csv_line(&records[1], &options);
        assert_eq!(line, "2,,plain");
    }

    #[test]
    fn csv_quoted_newline_and_crlf() {
        let options = CopyOptions::csv();
        let records = parse_csv("1,\"line1\nline2\"\r\n2,x\r\n", &options).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0][1], Some("line1\nline2".into()));
    }

    #[test]
    fn text_roundtrip() {
        let options = CopyOptions::default();
        let fields = vec![Some("a\tb".into()), None, Some("c\\d".into())];
        let line = write_text_line(&fields, &options);
        assert_eq!(line, "a\\tb\t\\N\tc\\\\d");
        assert_eq!(parse_text_line(&line, &options), fields);
    }
}
