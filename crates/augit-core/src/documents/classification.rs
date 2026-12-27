//! 文档签名分类、文本编码识别与严格解码规则。

use serde::{Deserialize, Serialize};
use std::fmt;

/// 文档内容的类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DocumentKind {
    Text,
    Markdown,
    Json,
    Png,
    Jpeg,
    Bmp,
    Gif,
    WebP,
    Binary,
    InvalidUtf8,
}

impl DocumentKind {
    /// 返回与既有桥接协议一致的枚举名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Markdown => "Markdown",
            Self::Json => "Json",
            Self::Png => "Png",
            Self::Jpeg => "Jpeg",
            Self::Bmp => "Bmp",
            Self::Gif => "Gif",
            Self::WebP => "WebP",
            Self::Binary => "Binary",
            Self::InvalidUtf8 => "InvalidUtf8",
        }
    }
}

impl fmt::Display for DocumentKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 只读文本实际解码时使用的字符编码。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DocumentTextEncoding {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
}

impl DocumentTextEncoding {
    /// 返回界面和日志中使用的编码名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Utf32Le => "UTF-32 LE",
            Self::Utf32Be => "UTF-32 BE",
        }
    }
}

impl fmt::Display for DocumentTextEncoding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 一次分类得到的类型、显示名称和文本编码。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentClassification {
    /// 文档类型。
    pub kind: DocumentKind,
    /// 界面显示的类型名称。
    pub type_name: String,
    /// 文本解码编码；图片、二进制和无效文本固定为 UTF-8，不参与解码。
    #[serde(default)]
    pub text_encoding: DocumentTextEncoding,
}

impl DocumentClassification {
    /// 创建 UTF-8 编码的分类，随后可用 [`Self::with_text_encoding`] 指定其他编码。
    pub fn new(kind: DocumentKind, type_name: impl Into<String>) -> Self {
        Self {
            kind,
            type_name: type_name.into(),
            text_encoding: DocumentTextEncoding::Utf8,
        }
    }

    /// 设置文本编码并返回自身，便于链式构造。
    pub fn with_text_encoding(mut self, text_encoding: DocumentTextEncoding) -> Self {
        self.text_encoding = text_encoding;
        self
    }

    /// 读取失败等场景使用的未知文件分类，与既有 C# 结果保持一致。
    pub fn unknown() -> Self {
        Self::new(DocumentKind::Binary, "未知文件")
    }

    /// 是否为可解码的普通文本（普通文本、Markdown 或 JSON）。
    pub fn is_text(&self) -> bool {
        matches!(
            self.kind,
            DocumentKind::Text | DocumentKind::Markdown | DocumentKind::Json
        )
    }

    /// 是否为受支持并可尝试解码的图片（PNG、JPEG 或 BMP）。
    pub fn is_supported_image(&self) -> bool {
        matches!(
            self.kind,
            DocumentKind::Png | DocumentKind::Jpeg | DocumentKind::Bmp
        )
    }

    /// 返回当前文本编码的显示名称。
    pub fn encoding_name(&self) -> &'static str {
        self.text_encoding.as_str()
    }
}

/// 严格解码失败时返回的错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDecodeError {
    /// 解码时使用的编码。
    pub encoding: DocumentTextEncoding,
    /// 原始输入中出错位置的字节偏移（从 0 开始）。
    pub byte_offset: usize,
}

impl fmt::Display for TextDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{} 编码在字节偏移 {} 处存在无效序列。",
            self.encoding, self.byte_offset
        )
    }
}

impl std::error::Error for TextDecodeError {}

const PNG_SIGNATURE: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
const JPEG_SIGNATURE: &[u8] = &[0xFF, 0xD8, 0xFF];
const BMP_SIGNATURE: &[u8] = b"BM";
const GIF87_SIGNATURE: &[u8] = b"GIF87a";
const GIF89_SIGNATURE: &[u8] = b"GIF89a";

const UTF32_BE_BOM: &[u8] = &[0x00, 0x00, 0xFE, 0xFF];
const UTF32_LE_BOM: &[u8] = &[0xFF, 0xFE, 0x00, 0x00];
const UTF16_BE_BOM: &[u8] = &[0xFE, 0xFF];
const UTF16_LE_BOM: &[u8] = &[0xFF, 0xFE];
const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// 文档分类、编码解码与安全截断规则。
pub struct DocumentClassifier;

impl DocumentClassifier {
    /// 按已知签名、BOM、无 BOM UTF-16 高置信度检测和严格 UTF-8 的顺序分类。
    ///
    /// `file_name` 只用于取扩展名（Markdown/JSON/普通文本），内容本身决定它是否可读。
    /// 空或纯空白文件名会触发 panic，对应既有 C# 的参数校验；来自用户输入的路径应先经过路径校验。
    pub fn classify(file_name: &str, content: &[u8]) -> DocumentClassification {
        assert!(
            !file_name.trim().is_empty(),
            "文件名不能为空或仅包含空白字符。"
        );

        if content.starts_with(PNG_SIGNATURE) {
            return DocumentClassification::new(DocumentKind::Png, "PNG 图片");
        }
        if content.starts_with(JPEG_SIGNATURE) {
            return DocumentClassification::new(DocumentKind::Jpeg, "JPEG 图片");
        }
        if content.starts_with(BMP_SIGNATURE) {
            return DocumentClassification::new(DocumentKind::Bmp, "BMP 图片");
        }
        if content.starts_with(GIF87_SIGNATURE) || content.starts_with(GIF89_SIGNATURE) {
            return DocumentClassification::new(DocumentKind::Gif, "GIF 二进制文件");
        }
        if content.len() >= 12 && content.starts_with(b"RIFF") && &content[8..12] == b"WEBP" {
            return DocumentClassification::new(DocumentKind::WebP, "WebP 二进制文件");
        }

        if has_known_binary_signature(content) {
            return DocumentClassification::new(DocumentKind::Binary, "二进制文件");
        }

        // 先按 BOM 识别 UTF-16/UTF-32：这些文本天然含大量 NUL 字节。
        if let Some(classification) = try_classify_bom_text(file_name, content) {
            return classification;
        }

        if content.contains(&0) {
            // 无 BOM 的 UTF-16 只在高置信度时接受；否则仍按二进制处理。
            if let Some(classification) = try_classify_bomless_utf16(file_name, content) {
                return classification;
            }
            return DocumentClassification::new(DocumentKind::Binary, "二进制文件");
        }

        if !Self::is_valid_utf8(content) {
            return DocumentClassification::new(DocumentKind::InvalidUtf8, "无效 UTF-8 文本");
        }

        create_text_classification(file_name, DocumentTextEncoding::Utf8)
    }

    /// 按分类中的编码严格解码文本，并自动去掉与编码对应的 BOM。
    pub fn decode_text(
        content: &[u8],
        classification: &DocumentClassification,
    ) -> Result<String, TextDecodeError> {
        let encoding = classification.text_encoding;
        let bom_length = encoding_bom_length(content, encoding);
        decode_payload(&content[bom_length..], encoding, bom_length)
    }

    /// 严格解码 UTF-8，并在存在 UTF-8 BOM 时去掉 BOM。
    pub fn decode_utf8(content: &[u8]) -> Result<String, TextDecodeError> {
        let (payload, bom_length) = if content.starts_with(UTF8_BOM) {
            (&content[3..], 3)
        } else {
            (content, 0)
        };
        decode_payload(payload, DocumentTextEncoding::Utf8, bom_length)
    }

    /// 判断内容是否为严格有效的 UTF-8（允许开头的 UTF-8 BOM）。
    pub fn is_valid_utf8(content: &[u8]) -> bool {
        Self::decode_utf8(content).is_ok()
    }

    /// 截断到完整字符边界，供大文件只读预览使用。
    ///
    /// UTF-16 按 2 字节、UTF-32 按 4 字节对齐；UTF-8 会回退掉末尾不完整的多字节序列。
    pub fn complete_text_prefix_length(content: &[u8], encoding: DocumentTextEncoding) -> usize {
        match encoding {
            DocumentTextEncoding::Utf16Le | DocumentTextEncoding::Utf16Be => {
                content.len() - (content.len() % 2)
            }
            DocumentTextEncoding::Utf32Le | DocumentTextEncoding::Utf32Be => {
                content.len() - (content.len() % 4)
            }
            DocumentTextEncoding::Utf8 => Self::complete_utf8_prefix_length(content),
        }
    }

    /// 返回字节切片中完整 UTF-8 字符前缀的长度。
    ///
    /// 末尾不足一个完整字符的序列会被整体丢弃；非续字节开头的异常尾字节按原 C# 规则保留。
    pub fn complete_utf8_prefix_length(bytes: &[u8]) -> usize {
        if bytes.is_empty() {
            return 0;
        }

        let mut index = bytes.len();
        let mut walked = 0usize;
        while index > 0 && walked < 3 && (bytes[index - 1] & 0xC0) == 0x80 {
            index -= 1;
            walked += 1;
        }

        if index == 0 {
            return 0;
        }

        let lead = bytes[index - 1];
        let expected = match lead {
            0x00..=0x7F => 1,
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 1,
        };
        let available = bytes.len() - index + 1;
        if available < expected {
            index - 1
        } else {
            bytes.len()
        }
    }
}

fn has_known_binary_signature(content: &[u8]) -> bool {
    content.starts_with(b"%PDF-")
        || content.starts_with(&[0x50, 0x4B, 0x03, 0x04])
        || content.starts_with(b"MZ")
        || content.starts_with(&[0x7F, 0x45, 0x4C, 0x46])
        || content.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C])
        || content.starts_with(&[0x1F, 0x8B])
}

fn create_text_classification(
    file_name: &str,
    encoding: DocumentTextEncoding,
) -> DocumentClassification {
    let extension = file_extension(file_name);
    if extension.eq_ignore_ascii_case(".md") || extension.eq_ignore_ascii_case(".markdown") {
        return DocumentClassification::new(DocumentKind::Markdown, "Markdown 文本")
            .with_text_encoding(encoding);
    }
    if extension.eq_ignore_ascii_case(".json") {
        return DocumentClassification::new(DocumentKind::Json, "JSON 文本")
            .with_text_encoding(encoding);
    }

    let type_name = if encoding == DocumentTextEncoding::Utf8 {
        "UTF-8 文本".to_owned()
    } else {
        format!("{} 文本", encoding.as_str())
    };
    DocumentClassification::new(DocumentKind::Text, type_name).with_text_encoding(encoding)
}

/// 与 .NET Windows 语义一致的扩展名提取：仅取最后一个路径分隔符之后的最后一个点。
fn file_extension(file_name: &str) -> &str {
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or("");
    match base.rfind('.') {
        Some(index) if index + 1 < base.len() => &base[index..],
        _ => "",
    }
}

fn try_classify_bom_text(file_name: &str, content: &[u8]) -> Option<DocumentClassification> {
    // 必须按 UTF-32 LE 先于 UTF-16 LE、UTF-32 BE 先于 UTF-16 BE 的顺序判断。
    if content.starts_with(UTF32_BE_BOM) {
        return try_decode_bom_text(
            file_name,
            &content[UTF32_BE_BOM.len()..],
            DocumentTextEncoding::Utf32Be,
        );
    }
    if content.starts_with(UTF32_LE_BOM) {
        return try_decode_bom_text(
            file_name,
            &content[UTF32_LE_BOM.len()..],
            DocumentTextEncoding::Utf32Le,
        );
    }
    if content.starts_with(UTF16_BE_BOM) {
        return try_decode_bom_text(
            file_name,
            &content[UTF16_BE_BOM.len()..],
            DocumentTextEncoding::Utf16Be,
        );
    }
    if content.starts_with(UTF16_BOM_PREFIX) {
        return try_decode_bom_text(file_name, &content[2..], DocumentTextEncoding::Utf16Le);
    }
    if content.starts_with(UTF8_BOM) {
        return try_decode_bom_text(
            file_name,
            &content[UTF8_BOM.len()..],
            DocumentTextEncoding::Utf8,
        );
    }
    None
}

// 单独命名以便清楚表达“UTF-16 LE 的两字节 BOM”；UTF-32 LE 的 BOM 更长，已先行匹配。
const UTF16_BOM_PREFIX: &[u8] = UTF16_LE_BOM;

fn try_decode_bom_text(
    file_name: &str,
    payload: &[u8],
    encoding: DocumentTextEncoding,
) -> Option<DocumentClassification> {
    let temporary =
        DocumentClassification::new(DocumentKind::Text, "").with_text_encoding(encoding);
    let decoded = DocumentClassifier::decode_text(payload, &temporary).ok()?;
    if !decoded.is_empty() && !is_text_like(&decoded) {
        return None;
    }
    Some(create_text_classification(file_name, encoding))
}

fn try_classify_bomless_utf16(file_name: &str, content: &[u8]) -> Option<DocumentClassification> {
    if content.len() < 4 || content.len() % 2 != 0 {
        return None;
    }

    let mut zero_on_even = 0usize;
    let mut zero_on_odd = 0usize;
    let mut index = 0usize;
    while index < content.len() {
        if content[index] == 0 {
            zero_on_even += 1;
        }
        if content[index + 1] == 0 {
            zero_on_odd += 1;
        }
        index += 2;
    }

    let preferred = if zero_on_odd >= zero_on_even {
        DocumentTextEncoding::Utf16Le
    } else {
        DocumentTextEncoding::Utf16Be
    };
    if zero_on_even.max(zero_on_odd) < content.len() / 8 {
        return None;
    }

    let candidates = if preferred == DocumentTextEncoding::Utf16Le {
        [DocumentTextEncoding::Utf16Le, DocumentTextEncoding::Utf16Be]
    } else {
        [DocumentTextEncoding::Utf16Be, DocumentTextEncoding::Utf16Le]
    };
    for encoding in candidates {
        let Some(candidate) = try_decode_bom_text(file_name, content, encoding) else {
            continue;
        };
        let Ok(text) = DocumentClassifier::decode_text(content, &candidate) else {
            continue;
        };
        if !is_text_like(&text) {
            continue;
        }
        return Some(candidate);
    }
    None
}

/// 与 .NET `char.IsControl` 一致：只排除 C0/C1 控制字符，允许 CR、LF、TAB。
fn is_text_like(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    for character in text.chars() {
        if matches!(character, '\r' | '\n' | '\t') {
            continue;
        }
        if character.is_control() {
            return false;
        }
    }
    true
}

fn encoding_bom_length(content: &[u8], encoding: DocumentTextEncoding) -> usize {
    match encoding {
        DocumentTextEncoding::Utf32Be if content.starts_with(UTF32_BE_BOM) => 4,
        DocumentTextEncoding::Utf32Le if content.starts_with(UTF32_LE_BOM) => 4,
        DocumentTextEncoding::Utf16Be if content.starts_with(UTF16_BE_BOM) => 2,
        DocumentTextEncoding::Utf16Le if content.starts_with(UTF16_LE_BOM) => 2,
        DocumentTextEncoding::Utf8 if content.starts_with(UTF8_BOM) => 3,
        _ => 0,
    }
}

fn decode_payload(
    payload: &[u8],
    encoding: DocumentTextEncoding,
    base_offset: usize,
) -> Result<String, TextDecodeError> {
    match encoding {
        DocumentTextEncoding::Utf8 => decode_utf8_payload(payload, base_offset),
        DocumentTextEncoding::Utf16Le => decode_utf16(payload, false, base_offset),
        DocumentTextEncoding::Utf16Be => decode_utf16(payload, true, base_offset),
        DocumentTextEncoding::Utf32Le => decode_utf32(payload, false, base_offset),
        DocumentTextEncoding::Utf32Be => decode_utf32(payload, true, base_offset),
    }
}

fn decode_utf8_payload(payload: &[u8], base_offset: usize) -> Result<String, TextDecodeError> {
    match std::str::from_utf8(payload) {
        Ok(text) => Ok(text.to_owned()),
        Err(error) => Err(TextDecodeError {
            encoding: DocumentTextEncoding::Utf8,
            byte_offset: base_offset + error.valid_up_to(),
        }),
    }
}

fn decode_utf16(
    payload: &[u8],
    big_endian: bool,
    base_offset: usize,
) -> Result<String, TextDecodeError> {
    let encoding = if big_endian {
        DocumentTextEncoding::Utf16Be
    } else {
        DocumentTextEncoding::Utf16Le
    };
    if payload.len() % 2 != 0 {
        return Err(TextDecodeError {
            encoding,
            byte_offset: base_offset + payload.len() - 1,
        });
    }

    let unit_at = |offset: usize| -> u16 {
        let bytes = [payload[offset], payload[offset + 1]];
        if big_endian {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        }
    };

    let mut output = String::with_capacity(payload.len() / 2);
    let mut offset = 0usize;
    while offset < payload.len() {
        let first = unit_at(offset);
        let error_offset = base_offset + offset;
        if (0xD800..=0xDBFF).contains(&first) {
            if offset + 2 >= payload.len() {
                return Err(TextDecodeError {
                    encoding,
                    byte_offset: error_offset,
                });
            }
            let second = unit_at(offset + 2);
            if !(0xDC00..=0xDFFF).contains(&second) {
                return Err(TextDecodeError {
                    encoding,
                    byte_offset: error_offset,
                });
            }
            let scalar = 0x10000 + (((first as u32) - 0xD800) << 10) + ((second as u32) - 0xDC00);
            output
                .push(char::from_u32(scalar).expect("合法的 UTF-16 代理对必然对应 Unicode 标量值"));
            offset += 4;
        } else if (0xDC00..=0xDFFF).contains(&first) {
            return Err(TextDecodeError {
                encoding,
                byte_offset: error_offset,
            });
        } else {
            output.push(char::from_u32(first as u32).expect("非代理项的 u16 均为合法标量值"));
            offset += 2;
        }
    }
    Ok(output)
}

fn decode_utf32(
    payload: &[u8],
    big_endian: bool,
    base_offset: usize,
) -> Result<String, TextDecodeError> {
    let encoding = if big_endian {
        DocumentTextEncoding::Utf32Be
    } else {
        DocumentTextEncoding::Utf32Le
    };
    if payload.len() % 4 != 0 {
        return Err(TextDecodeError {
            encoding,
            byte_offset: base_offset + payload.len() - payload.len() % 4,
        });
    }

    let mut output = String::with_capacity(payload.len() / 4);
    let mut offset = 0usize;
    while offset < payload.len() {
        let bytes = [
            payload[offset],
            payload[offset + 1],
            payload[offset + 2],
            payload[offset + 3],
        ];
        let scalar = if big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        };
        match char::from_u32(scalar) {
            Some(character) => output.push(character),
            None => {
                return Err(TextDecodeError {
                    encoding,
                    byte_offset: base_offset + offset,
                });
            }
        }
        offset += 4;
    }
    Ok(output)
}
