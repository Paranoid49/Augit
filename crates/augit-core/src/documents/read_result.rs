//! 只读文档读取结果模型。

use super::classification::DocumentClassification;
use super::line_endings::DocumentLineEndings;
use serde::{Deserialize, Serialize};

/// 一次只读文档读取的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DocumentReadStatus {
    /// 文本完整读取并解码成功。
    TextReady,
    /// 图片头部有效且在大小与像素限制内，可交给图片解码器。
    ImageReady,
    /// 二进制摘要：仅提供路径、大小与类型。
    BinarySummary,
    /// 文本超过内容加载上限，仅返回前若干字节的只读预览。
    TextPreview,
    /// 旧版“文本过大且无正文”状态，仅为兼容保留；当前文本读取使用 [`Self::TextPreview`]。
    TextTooLarge,
    /// 图片超过文件大小或解码像素上限。
    ImageTooLarge,
    /// 内容不是有效 UTF-8 文本，不输出替换字符。
    InvalidUtf8,
    /// 图片头部无法解析出有效尺寸或实际解码失败。
    ImageDecodeFailed,
    /// 文件或所在目录不存在、被删除或重命名。
    Missing,
    /// 没有访问权限或读取时发生 I/O 错误。
    AccessDenied,
    /// 路径越出工作区，或链接目标失效、循环、不在本机固定磁盘。
    UnsafeTarget,
}

impl DocumentReadStatus {
    /// 返回与既有桥接协议一致的枚举名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TextReady => "TextReady",
            Self::ImageReady => "ImageReady",
            Self::BinarySummary => "BinarySummary",
            Self::TextPreview => "TextPreview",
            Self::TextTooLarge => "TextTooLarge",
            Self::ImageTooLarge => "ImageTooLarge",
            Self::InvalidUtf8 => "InvalidUtf8",
            Self::ImageDecodeFailed => "ImageDecodeFailed",
            Self::Missing => "Missing",
            Self::AccessDenied => "AccessDenied",
            Self::UnsafeTarget => "UnsafeTarget",
        }
    }
}

impl std::fmt::Display for DocumentReadStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 只读文档接口的结构化结果。字段与桥接层的 JSON 载荷一一对应。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentReadResult {
    /// 读取状态。
    pub status: DocumentReadStatus,
    /// 调用方请求的路径。
    pub requested_path: String,
    /// 解析后的实际路径；失败时可能等于请求路径。
    pub resolved_path: String,
    /// 内容分类。未知/早期失败时使用 [`DocumentClassification::unknown`]。
    pub classification: DocumentClassification,
    /// 文件总字节数；早期失败为 0。
    pub file_size: u64,
    /// 完整文本或只读预览正文，仅文本状态有值。
    pub text: Option<String>,
    /// 图片像素宽度，仅图片状态可能提供。
    pub pixel_width: Option<i32>,
    /// 图片像素高度，仅图片状态可能提供。
    pub pixel_height: Option<i32>,
    /// 面向用户的结果说明；正常文本/图片状态为空字符串。
    pub message: String,
    /// 换行格式；仅文本视图由服务填写，其余默认 `Unknown`。
    #[serde(default)]
    pub line_endings: DocumentLineEndings,
    /// 只读预览实际读取的字节数，仅 [`DocumentReadStatus::TextPreview`] 有值。
    #[serde(default)]
    pub preview_bytes: Option<u64>,
}

impl DocumentReadResult {
    /// 缺失的文件不能在外部打开；其他状态可交给系统默认程序打开。
    pub fn can_open_externally(&self) -> bool {
        self.status != DocumentReadStatus::Missing
    }
}
