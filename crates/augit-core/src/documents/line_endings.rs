//! 文本换行格式检测。

use serde::{Deserialize, Serialize};

/// 文本使用的换行格式。`Unknown` 只作为结果的默认值，检测器不会返回它。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DocumentLineEndings {
    #[default]
    Unknown,
    None,
    Lf,
    CrLf,
    Cr,
    Mixed,
}

impl DocumentLineEndings {
    /// 返回与既有探测结果一致的名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::None => "None",
            Self::Lf => "Lf",
            Self::CrLf => "CrLf",
            Self::Cr => "Cr",
            Self::Mixed => "Mixed",
        }
    }
}

/// 按已解码文本或 UTF-8 字节检测换行格式。
pub struct DocumentLineEndingDetector;

impl DocumentLineEndingDetector {
    /// 检测 UTF-8 文本或原始 UTF-8 字节的换行格式。
    ///
    /// `\r` 与 `\n` 不会出现在 UTF-8 多字节序列内部，因此对有效 UTF-8 字节直接扫描与解码后扫描等价。
    pub fn detect(input: impl AsRef<[u8]>) -> DocumentLineEndings {
        let bytes = input.as_ref();
        let mut kinds = 0u8;
        let mut index = 0usize;
        while index < bytes.len() {
            match bytes[index] {
                b'\n' => {
                    kinds |= 1;
                    index += 1;
                }
                b'\r' => {
                    if index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
                        kinds |= 2;
                        index += 2;
                    } else {
                        kinds |= 4;
                        index += 1;
                    }
                }
                _ => {
                    index += 1;
                    continue;
                }
            }
            if kinds & (kinds - 1) != 0 {
                return DocumentLineEndings::Mixed;
            }
        }
        match kinds {
            1 => DocumentLineEndings::Lf,
            2 => DocumentLineEndings::CrLf,
            4 => DocumentLineEndings::Cr,
            _ => DocumentLineEndings::None,
        }
    }

    /// 检测已解码文本的换行格式（对 UTF-16/UTF-32 解码结果同样适用）。
    pub fn detect_text(text: &str) -> DocumentLineEndings {
        Self::detect(text)
    }

    /// 仅扫描 UTF-8 字节中的换行序列。
    pub fn detect_utf8(utf8: &[u8]) -> DocumentLineEndings {
        Self::detect(utf8)
    }
}
