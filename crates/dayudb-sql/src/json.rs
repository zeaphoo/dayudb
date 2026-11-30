//! 极小的 JSON 实现：供 `JSONB` 类型使用。
//!
//! 只保留语义必要的部分：解析、规范化输出、按键/下标取值、包含判断。
//! 对象键按字典序输出（与 PostgreSQL 的 `jsonb` 一致），数字用 `BigDecimal`
//! 归一化后输出，避免 `1.0` 与 `1` 被当成不同的值。

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::str::FromStr;

use bigdecimal::BigDecimal;

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(BigDecimal),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl Json {
    pub fn parse(text: &str) -> Result<Self> {
        let mut parser = Parser {
            chars: text.chars().collect(),
            pos: 0,
            depth: 0,
        };
        let value = parser.parse_value()?;
        parser.skip_ws();
        if parser.pos != parser.chars.len() {
            return Err(Error::sql("22P02", "invalid input syntax for type json"));
        }
        Ok(value)
    }

    /// 规范文本：对象键有序、数字归一化、无多余空白。
    #[must_use]
    pub fn to_canonical(&self) -> String {
        let mut out = String::new();
        self.write_canonical(&mut out);
        out
    }

    fn write_canonical(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Number(value) => out.push_str(&canonical_number(value)),
            Json::String(value) => write_string(out, value),
            Json::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    item.write_canonical(out);
                }
                out.push(']');
            }
            Json::Object(entries) => {
                out.push('{');
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    write_string(out, key);
                    out.push_str(": ");
                    value.write_canonical(out);
                }
                out.push('}');
            }
        }
    }

    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Json::Null => "null",
            Json::Bool(_) => "boolean",
            Json::Number(_) => "number",
            Json::String(_) => "string",
            Json::Array(_) => "array",
            Json::Object(_) => "object",
        }
    }

    #[must_use]
    pub fn get_key(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.get(key),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_index(&self, index: i64) -> Option<&Json> {
        let Json::Array(items) = self else {
            return None;
        };
        let position = if index < 0 {
            items.len() as i64 + index
        } else {
            index
        };
        if position < 0 {
            return None;
        }
        items.get(position as usize)
    }

    /// PostgreSQL 的 `@>`：左边是否包含右边。
    #[must_use]
    pub fn contains(&self, other: &Json) -> bool {
        match (self, other) {
            (Json::Object(left), Json::Object(right)) => right.iter().all(|(key, value)| {
                left.get(key)
                    .is_some_and(|candidate| candidate.contains(value))
            }),
            (Json::Array(left), Json::Array(right)) => right.iter().all(|value| {
                left.iter()
                    .any(|candidate| candidate.contains(value) || candidate == value)
            }),
            (Json::Object(_), Json::Array(_)) => false,
            _ => self == other,
        }
    }

    /// 按路径逐层取值：字符串键取对象字段，整数取数组下标。
    #[must_use]
    pub fn extract_path(&self, path: &[Json]) -> Option<&Json> {
        let mut current = self;
        for step in path {
            current = match step {
                Json::String(key) => current.get_key(key)?,
                Json::Number(number) => current.get_index(number.to_string().parse().ok()?)?,
                _ => return None,
            };
        }
        Some(current)
    }
}

fn canonical_number(value: &BigDecimal) -> String {
    let normalized = value.normalized().to_string();
    if normalized == "-0" {
        "0".to_string()
    } else {
        normalized
    }
}

fn write_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Json> {
        self.depth += 1;
        if self.depth > 1000 {
            self.depth -= 1;
            return Err(Error::sql(
                "54001",
                "JSON nesting depth exceeds the maximum of 1000",
            ));
        }
        let result = self.parse_value_inner();
        self.depth -= 1;
        result
    }

    fn parse_value_inner(&mut self) -> Result<Json> {
        self.skip_ws();
        match self.peek() {
            Some('{') => self.parse_object(),
            Some('[') => self.parse_array(),
            Some('"') => Ok(Json::String(self.parse_string()?)),
            Some('t') => self.parse_keyword("true", Json::Bool(true)),
            Some('f') => self.parse_keyword("false", Json::Bool(false)),
            Some('n') => self.parse_keyword("null", Json::Null),
            Some(ch) if ch == '-' || ch.is_ascii_digit() => self.parse_number(),
            _ => Err(Error::sql("22P02", "invalid input syntax for type json")),
        }
    }

    fn parse_keyword(&mut self, keyword: &str, value: Json) -> Result<Json> {
        for expected in keyword.chars() {
            if self.peek() != Some(expected) {
                return Err(Error::sql("22P02", "invalid input syntax for type json"));
            }
            self.pos += 1;
        }
        Ok(value)
    }

    fn parse_object(&mut self) -> Result<Json> {
        self.pos += 1;
        let mut entries = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(':') {
                return Err(Error::sql("22P02", "invalid input syntax for type json"));
            }
            self.pos += 1;
            let value = self.parse_value()?;
            entries.insert(key, value);
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                }
                Some('}') => {
                    self.pos += 1;
                    return Ok(Json::Object(entries));
                }
                _ => return Err(Error::sql("22P02", "invalid input syntax for type json")),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Json> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.pos += 1;
                }
                Some(']') => {
                    self.pos += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(Error::sql("22P02", "invalid input syntax for type json")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String> {
        if self.peek() != Some('"') {
            return Err(Error::sql("22P02", "invalid input syntax for type json"));
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(ch) = self.peek() else {
                return Err(Error::sql("22P02", "unterminated json string"));
            };
            self.pos += 1;
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let Some(escape) = self.peek() else {
                        return Err(Error::sql("22P02", "unterminated json escape"));
                    };
                    self.pos += 1;
                    match escape {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let mut code = 0u32;
                            for _ in 0..4 {
                                let Some(digit) = self.peek() else {
                                    return Err(Error::sql("22P02", "truncated \\u escape"));
                                };
                                let value = digit
                                    .to_digit(16)
                                    .ok_or_else(|| Error::sql("22P02", "invalid \\u escape"))?;
                                code = code * 16 + value;
                                self.pos += 1;
                            }
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        _ => return Err(Error::sql("22P02", "invalid json escape")),
                    }
                }
                ch => out.push(ch),
            }
        }
    }

    fn parse_number(&mut self) -> Result<Json> {
        let start = self.pos;
        if self.peek() == Some('-') {
            self.pos += 1;
        }
        while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') {
            self.pos += 1;
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if self.peek().is_some_and(|ch| ch == 'e' || ch == 'E') {
            self.pos += 1;
            if self.peek().is_some_and(|ch| ch == '+' || ch == '-') {
                self.pos += 1;
            }
            while self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        BigDecimal::from_str(&text)
            .map(Json::Number)
            .map_err(|_| Error::sql("22P02", "invalid number in json"))
    }
}

impl PartialOrd for Json {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Json {
    fn cmp(&self, other: &Self) -> Ordering {
        self.to_canonical().cmp(&other.to_canonical())
    }
}
