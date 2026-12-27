//! 严格 JSON 解析、两空格格式化与按 Unicode 标量计数的错误定位。

use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// JSON 展示结果。格式错误时 `display_text` 保留调用方传入的原文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonDisplayResult {
    /// 输入是否为合法且可展示的 JSON。
    pub is_valid: bool,
    /// 合法时为格式化文本，非法时为原始输入。
    pub display_text: String,
    /// 格式错误所在行，从 1 开始；合法时为 `None`。
    pub error_line: Option<u64>,
    /// 格式错误所在列，从 1 开始并按 Unicode 标量计数；合法时为 `None`。
    pub error_column: Option<u64>,
}

impl JsonDisplayResult {
    /// 构造成功结果。
    pub fn success(formatted_text: impl Into<String>) -> Self {
        Self {
            is_valid: true,
            display_text: formatted_text.into(),
            error_line: None,
            error_column: None,
        }
    }

    /// 构造失败结果，展示文本保持原始输入。
    pub fn failure(source: impl Into<String>, line: u64, column: u64) -> Self {
        Self {
            is_valid: false,
            display_text: source.into(),
            error_line: Some(line),
            error_column: Some(column),
        }
    }
}

/// JSON 严格解析与只读展示格式化器。
pub struct JsonDisplayFormatter;

impl JsonDisplayFormatter {
    /// 解析并格式化 JSON。
    ///
    /// 规则：拒绝注释、尾逗号、单引号、未加引号键和非法数字；保留对象键的原有顺序与重复键；
    /// 数字保留原始写法；输出两个空格缩进并使用 LF 换行。任何失败都原样返回 `source`。
    pub fn format(source: &str) -> JsonDisplayResult {
        match parse_document(source) {
            Ok(value) => {
                let mut formatted = String::with_capacity(source.len() + source.len() / 4);
                write_value(&value, 0, &mut formatted);
                JsonDisplayResult::success(formatted)
            }
            Err(byte_position) => {
                let (line, column) = line_and_column(source, byte_position);
                JsonDisplayResult::failure(source, line, column)
            }
        }
    }
}

/// 与 System.Text.Json 默认值保持一致的嵌套深度上限。
const MAX_DEPTH: usize = 64;

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

fn parse_document(source: &str) -> Result<JsonValue, usize> {
    let mut parser = Parser {
        source,
        bytes: source.as_bytes(),
        position: 0,
    };
    parser.skip_whitespace();
    if parser.position == parser.bytes.len() {
        return Err(parser.position);
    }
    let value = parser.parse_value(0)?;
    parser.skip_whitespace();
    if parser.position != parser.bytes.len() {
        return Err(parser.position);
    }
    Ok(value)
}

struct Parser<'a> {
    source: &'a str,
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn skip_whitespace(&mut self) {
        while let Some(byte) = self.peek() {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, usize> {
        match self.peek() {
            Some(b'{') => self.parse_object(depth),
            Some(b'[') => self.parse_array(depth),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => {
                self.parse_literal(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.parse_literal(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'n') => {
                self.parse_literal(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            _ => Err(self.position),
        }
    }

    fn parse_literal(&mut self, literal: &[u8]) -> Result<(), usize> {
        let start = self.position;
        for (index, expected) in literal.iter().enumerate() {
            let current = self.position + index;
            match self.bytes.get(current) {
                Some(actual) if actual == expected => {}
                Some(_) => return Err(current),
                None => return Err(self.bytes.len()),
            }
        }
        self.position = start + literal.len();
        Ok(())
    }

    fn parse_number(&mut self) -> Result<JsonValue, usize> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }

        match self.peek() {
            Some(b'0') => {
                self.position += 1;
            }
            Some(b'1'..=b'9') => {
                self.position += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            _ => return Err(self.position),
        }

        if self.peek() == Some(b'.') {
            self.position += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.position);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }

        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.position += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.position);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }

        Ok(JsonValue::Number(
            self.source[start..self.position].to_owned(),
        ))
    }

    fn parse_string(&mut self) -> Result<String, usize> {
        debug_assert_eq!(self.peek(), Some(b'"'));
        self.position += 1;
        let mut output = String::new();
        let mut run_start = self.position;

        loop {
            let Some(byte) = self.peek() else {
                return Err(self.bytes.len());
            };
            match byte {
                b'"' => {
                    output.push_str(&self.source[run_start..self.position]);
                    self.position += 1;
                    return Ok(output);
                }
                b'\\' => {
                    output.push_str(&self.source[run_start..self.position]);
                    self.position += 1;
                    let Some(escape) = self.peek() else {
                        return Err(self.bytes.len());
                    };
                    self.position += 1;
                    match escape {
                        b'"' => output.push('"'),
                        b'\\' => output.push('\\'),
                        b'/' => output.push('/'),
                        b'b' => output.push('\u{0008}'),
                        b'f' => output.push('\u{000C}'),
                        b'n' => output.push('\n'),
                        b'r' => output.push('\r'),
                        b't' => output.push('\t'),
                        b'u' => {
                            let first = self.parse_hex_quad()?;
                            if (0xD800..=0xDBFF).contains(&first) {
                                if self.peek() != Some(b'\\')
                                    || self.bytes.get(self.position + 1) != Some(&b'u')
                                {
                                    // System.Text.Json 能解析孤立代理项，但在重新序列化时失败；
                                    // 既有格式化器把该异常定位为第 1 行第 1 列。
                                    return Err(0);
                                }
                                self.position += 2;
                                let second = self.parse_hex_quad()?;
                                if !(0xDC00..=0xDFFF).contains(&second) {
                                    return Err(0);
                                }
                                let scalar = 0x10000
                                    + (((first as u32) - 0xD800) << 10)
                                    + ((second as u32) - 0xDC00);
                                output.push(
                                    char::from_u32(scalar)
                                        .expect("合法的代理对必然对应 Unicode 标量值"),
                                );
                            } else if (0xDC00..=0xDFFF).contains(&first) {
                                return Err(0);
                            } else {
                                output.push(
                                    char::from_u32(first as u32)
                                        .expect("非代理项的 u16 必然对应 Unicode 标量值"),
                                );
                            }
                        }
                        _ => return Err(self.position - 1),
                    }
                    run_start = self.position;
                }
                0x00..=0x1F => return Err(self.position),
                _ => self.position += 1,
            }
        }
    }

    fn parse_hex_quad(&mut self) -> Result<u16, usize> {
        let mut value = 0u16;
        for _ in 0..4 {
            let Some(byte) = self.peek() else {
                return Err(self.bytes.len());
            };
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u16,
                b'a'..=b'f' => (byte - b'a' + 10) as u16,
                b'A'..=b'F' => (byte - b'A' + 10) as u16,
                _ => return Err(self.position),
            };
            value = (value << 4) | digit;
            self.position += 1;
        }
        Ok(value)
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, usize> {
        if depth >= MAX_DEPTH {
            return Err(self.position);
        }
        self.position += 1;
        let mut values = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b']') {
            self.position += 1;
            return Ok(JsonValue::Array(values));
        }

        loop {
            let value = self.parse_value(depth + 1)?;
            values.push(value);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.consume_comma()?;
                }
                Some(b']') => {
                    self.position += 1;
                    break;
                }
                _ => return Err(self.position),
            }
        }
        Ok(JsonValue::Array(values))
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, usize> {
        if depth >= MAX_DEPTH {
            return Err(self.position);
        }
        self.position += 1;
        let mut entries = Vec::new();
        self.skip_whitespace();
        if self.peek() == Some(b'}') {
            self.position += 1;
            return Ok(JsonValue::Object(entries));
        }

        loop {
            if self.peek() != Some(b'"') {
                return Err(self.position);
            }
            let key = self.parse_string()?;
            self.skip_whitespace();
            if self.peek() != Some(b':') {
                return Err(self.position);
            }
            self.position += 1;
            self.skip_whitespace();
            let value = self.parse_value(depth + 1)?;
            entries.push((key, value));
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => {
                    self.consume_comma()?;
                }
                Some(b'}') => {
                    self.position += 1;
                    break;
                }
                _ => return Err(self.position),
            }
        }
        Ok(JsonValue::Object(entries))
    }

    fn consume_comma(&mut self) -> Result<(), usize> {
        let comma_position = self.position;
        self.position += 1;
        let after_comma = self.position;
        self.skip_whitespace();
        if self.position == self.bytes.len() && self.position == after_comma {
            // System.Text.Json 在逗号后立即遇到 EOF 时，把错误位置落在逗号上；
            // 若逗号后还有空白，则落在空白后的 EOF。这里保持同一行列换算结果。
            return Err(comma_position);
        }
        Ok(())
    }
}

fn write_value(value: &JsonValue, level: usize, output: &mut String) {
    match value {
        JsonValue::Null => output.push_str("null"),
        JsonValue::Bool(true) => output.push_str("true"),
        JsonValue::Bool(false) => output.push_str("false"),
        JsonValue::Number(raw) => output.push_str(raw),
        JsonValue::String(text) => write_json_string(text, output),
        JsonValue::Array(values) => {
            if values.is_empty() {
                output.push_str("[]");
                return;
            }
            output.push_str("[\n");
            for (index, item) in values.iter().enumerate() {
                if index > 0 {
                    output.push_str(",\n");
                }
                push_indent(output, level + 1);
                write_value(item, level + 1, output);
            }
            output.push('\n');
            push_indent(output, level);
            output.push(']');
        }
        JsonValue::Object(entries) => {
            if entries.is_empty() {
                output.push_str("{}");
                return;
            }
            output.push_str("{\n");
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    output.push_str(",\n");
                }
                push_indent(output, level + 1);
                write_json_string(key, output);
                output.push_str(": ");
                write_value(item, level + 1, output);
            }
            output.push('\n');
            push_indent(output, level);
            output.push('}');
        }
    }
}

fn push_indent(output: &mut String, level: usize) {
    for _ in 0..level * 2 {
        output.push(' ');
    }
}

fn write_json_string(text: &str, output: &mut String) {
    output.push('"');
    for character in text.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\u{0008}' => output.push_str("\\b"),
            '\u{000C}' => output.push_str("\\f"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            c if should_escape_character(c) => write_unicode_escape(c as u32, output),
            c => output.push(c),
        }
    }
    output.push('"');
}

fn should_escape_character(character: char) -> bool {
    let value = character as u32;
    value < 0x20
        || (0x7F..=0x9F).contains(&value)
        || matches!(
            value,
            0x00A0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF
        )
}

fn write_unicode_escape(scalar: u32, output: &mut String) {
    let _ = write!(output, "\\u{scalar:04X}");
}

fn line_and_column(source: &str, byte_position: usize) -> (u64, u64) {
    let mut position = byte_position.min(source.len());
    while position > 0 && !source.is_char_boundary(position) {
        position -= 1;
    }

    let prefix = &source[..position];
    let mut line = 1u64;
    let mut line_start = 0usize;
    for (index, byte) in prefix.bytes().enumerate() {
        if byte == b'\n' {
            line += 1;
            line_start = index + 1;
        }
    }
    let column = source[line_start..position].chars().count() as u64 + 1;
    (line, column)
}
