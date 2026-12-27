//! 只读文档读取：复用 `augit-core` 的分类、编码、限制与换行规则。
//!
//! 读取结果不写回文件。超过内容加载上限的文本返回前 2500 KB 只读预览，
//! 截断边界落在完整字符上；图片只读取头部尺寸并校验 25 MB / 2500 万像素边界。

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Deref;
use std::path::Path;

use augit_core::documents::{
    DocumentClassification, DocumentClassifier, DocumentKind, DocumentLimits,
    DocumentLineEndingDetector, DocumentLineEndings, DocumentReadResult, DocumentReadStatus,
    ImageDimensionsReader,
};
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::files::path_util::{self, is_reparse_point};
use crate::files::WorkspaceDirectoryService;

const HEADER_SIZE: usize = 64 * 1024;

/// 与 `document/read` 返回值兼容的读取结果：核心结果字段平铺，并附带图片 data URL/MIME。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentReadData {
    #[serde(flatten)]
    pub result: DocumentReadResult,
    /// 图片原始字节（仅 ImageReady 时读取）。
    #[serde(skip)]
    pub data: Option<Vec<u8>>,
    /// 图片 MIME；非 ImageReady 为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    /// 可直接用作 `<img src>` 的 base64 data URL；仅 ImageReady 有值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
}

impl Deref for DocumentReadData {
    type Target = DocumentReadResult;

    fn deref(&self) -> &Self::Target {
        &self.result
    }
}

pub struct ReadOnlyDocumentService;

impl ReadOnlyDocumentService {
    /// 同步读取文档，返回核心 `DocumentReadResult`；不修改磁盘内容。
    pub fn read<P: AsRef<Path>, Q: AsRef<Path>>(workspace_root: P, path: Q) -> DocumentReadResult {
        read_document(workspace_root.as_ref(), path.as_ref())
    }

    /// 读取文档并附带桥接渲染图片所需的原始字节/MIME/data URL。
    pub fn read_with_data<P: AsRef<Path>, Q: AsRef<Path>>(
        workspace_root: P,
        path: Q,
    ) -> DocumentReadData {
        let result = Self::read(workspace_root, path);
        let mut data = None;
        let mut mime = None;
        let mut data_url = None;
        if result.status == DocumentReadStatus::ImageReady {
            if let Ok(bytes) = fs::read(&result.resolved_path) {
                let kind = result.classification.kind;
                let image_mime_value = image_mime(kind);
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                data_url = Some(format!("data:{image_mime_value};base64,{encoded}"));
                mime = Some(image_mime_value.to_owned());
                data = Some(bytes);
            }
        }
        DocumentReadData {
            result,
            data,
            mime,
            data_url,
        }
    }
}

/// 自由函数别名。
pub fn read<P: AsRef<Path>, Q: AsRef<Path>>(workspace_root: P, path: Q) -> DocumentReadResult {
    ReadOnlyDocumentService::read(workspace_root, path)
}

/// 文件扩展名/内容对应的图片 MIME，与 C# `ImageMime` 保持一致。
pub fn image_mime(kind: DocumentKind) -> &'static str {
    match kind {
        DocumentKind::Png => "image/png",
        DocumentKind::Jpeg => "image/jpeg",
        DocumentKind::Bmp => "image/bmp",
        DocumentKind::Gif => "image/gif",
        DocumentKind::WebP => "image/webp",
        _ => "application/octet-stream",
    }
}

fn read_document(workspace_root: &Path, path: &Path) -> DocumentReadResult {
    let raw_path = path.to_string_lossy().into_owned();
    if raw_path.trim().is_empty() {
        return failure(
            DocumentReadStatus::Missing,
            &raw_path,
            &raw_path,
            "文件路径无效。",
        );
    }
    let requested = match path_util::full_path(path) {
        Ok(path) => path,
        Err(_) => {
            return failure(
                DocumentReadStatus::Missing,
                &raw_path,
                &raw_path,
                "文件路径无效。",
            )
        }
    };
    let requested_text = requested.to_string_lossy().into_owned();
    let workspace = match path_util::full_path(workspace_root) {
        Ok(path) => path,
        Err(_) => {
            return failure(
                DocumentReadStatus::UnsafeTarget,
                &requested_text,
                &requested_text,
                "请求的文件不在当前工作区内。",
            )
        }
    };
    let workspace_text = workspace.to_string_lossy().into_owned();
    if !augit_core::files::WorkspacePathRules::is_within(&workspace_text, &requested_text) {
        return failure(
            DocumentReadStatus::UnsafeTarget,
            &requested_text,
            &requested_text,
            "请求的文件不在当前工作区内。",
        );
    }

    let Some(resolved) = resolve_readable_path(&requested) else {
        return failure(
            DocumentReadStatus::UnsafeTarget,
            &requested_text,
            &requested_text,
            "符号链接目标失效、循环或不在本机固定磁盘上。",
        );
    };
    let resolved_text = resolved.to_string_lossy().into_owned();
    if !resolved.is_file() {
        return failure(
            DocumentReadStatus::Missing,
            &requested_text,
            &resolved_text,
            "文件已被删除、重命名或替换。",
        );
    }

    match read_opened(&requested_text, &resolved, &resolved_text) {
        Ok(result) => result,
        Err(error) => map_read_error(error, &requested_text, &resolved_text, &resolved),
    }
}

fn resolve_readable_path(requested: &Path) -> Option<std::path::PathBuf> {
    match fs::symlink_metadata(requested) {
        Ok(metadata) => {
            if is_reparse_point(&metadata) {
                let target = fs::canonicalize(requested).ok()?;
                let target = strip_verbatim_prefix(target);
                if !target.is_file() {
                    return None;
                }
                if !WorkspaceDirectoryService::is_fixed_local_path(&target) {
                    return None;
                }
                Some(target)
            } else if requested.is_file() {
                if !WorkspaceDirectoryService::is_fixed_local_path(requested) {
                    return None;
                }
                Some(requested.to_path_buf())
            } else {
                // 目录、设备等交给上层按 Missing 处理，与 File.Exists 一致。
                Some(requested.to_path_buf())
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // 不存在的普通路径继续由打开阶段返回 Missing；失效链接通常仍有重解析元数据。
            Some(requested.to_path_buf())
        }
        Err(_) => None,
    }
}

fn read_opened(
    requested_text: &str,
    resolved: &Path,
    resolved_text: &str,
) -> io::Result<DocumentReadResult> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // 与 C# FileShare.ReadWrite | FileShare.Delete 一致，读取期间不阻止保存或替换。
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;
        const FILE_SHARE_DELETE: u32 = 0x4;
        options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    let mut file = options.open(resolved)?;
    let length = file.metadata()?.len();
    let header_length = usize::try_from(length.min(HEADER_SIZE as u64)).unwrap_or(HEADER_SIZE);
    let mut header = vec![0u8; header_length];
    file.read_exact(&mut header)?;
    let header_classification = DocumentClassifier::classify(requested_text, &header);

    if header_classification.is_supported_image() {
        return Ok(read_image(
            requested_text,
            resolved_text,
            length,
            header_classification,
            &header,
        ));
    }

    if matches!(
        header_classification.kind,
        DocumentKind::Gif | DocumentKind::WebP | DocumentKind::Binary
    ) {
        return Ok(DocumentReadResult {
            status: DocumentReadStatus::BinarySummary,
            requested_path: requested_text.to_owned(),
            resolved_path: resolved_text.to_owned(),
            classification: header_classification,
            file_size: length,
            text: None,
            pixel_width: None,
            pixel_height: None,
            message: "此文件只提供二进制摘要，可使用系统默认程序打开。".to_owned(),
            line_endings: DocumentLineEndings::Unknown,
            preview_bytes: None,
        });
    }

    if length > DocumentLimits::content_load_limit(requested_text) {
        let preview_bytes = length.min(DocumentLimits::preview_limit(requested_text));
        let preview_length = usize::try_from(preview_bytes).unwrap_or(0);
        let mut preview = vec![0u8; preview_length];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut preview)?;
        let usable = DocumentClassifier::complete_text_prefix_length(
            &preview,
            header_classification.text_encoding,
        );
        let prefix = &preview[..usable];
        let preview_classification = DocumentClassifier::classify(requested_text, prefix);
        let preview_text = match DocumentClassifier::decode_text(prefix, &preview_classification) {
            Ok(text) => text,
            Err(_) => {
                return Ok(failure(
                    DocumentReadStatus::InvalidUtf8,
                    requested_text,
                    resolved_text,
                    "文件不是有效的 UTF-8。",
                ))
            }
        };
        let line_endings = DocumentLineEndingDetector::detect_text(&preview_text);
        let message = format!(
            "文件过大（{}）。这里显示前 {} 的只读预览。",
            format_size(length),
            format_size(preview_bytes)
        );
        return Ok(DocumentReadResult {
            status: DocumentReadStatus::TextPreview,
            requested_path: requested_text.to_owned(),
            resolved_path: resolved_text.to_owned(),
            classification: preview_classification,
            file_size: length,
            text: Some(preview_text),
            pixel_width: None,
            pixel_height: None,
            message,
            line_endings,
            preview_bytes: Some(preview_bytes),
        });
    }

    let content_length = usize::try_from(length).unwrap_or(0);
    let mut content = vec![0u8; content_length];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut content)?;
    let classification = DocumentClassifier::classify(requested_text, &content);
    if classification.kind == DocumentKind::InvalidUtf8 {
        return Ok(DocumentReadResult {
            status: DocumentReadStatus::InvalidUtf8,
            requested_path: requested_text.to_owned(),
            resolved_path: resolved_text.to_owned(),
            classification,
            file_size: length,
            text: None,
            pixel_width: None,
            pixel_height: None,
            message: "文件不是有效的 UTF-8。".to_owned(),
            line_endings: DocumentLineEndings::Unknown,
            preview_bytes: None,
        });
    }
    if !classification.is_text() {
        return Ok(DocumentReadResult {
            status: DocumentReadStatus::BinarySummary,
            requested_path: requested_text.to_owned(),
            resolved_path: resolved_text.to_owned(),
            classification,
            file_size: length,
            text: None,
            pixel_width: None,
            pixel_height: None,
            message: "此文件只提供二进制摘要，可使用系统默认程序打开。".to_owned(),
            line_endings: DocumentLineEndings::Unknown,
            preview_bytes: None,
        });
    }
    let text = match DocumentClassifier::decode_text(&content, &classification) {
        Ok(text) => text,
        Err(_) => {
            return Ok(DocumentReadResult {
                status: DocumentReadStatus::InvalidUtf8,
                requested_path: requested_text.to_owned(),
                resolved_path: resolved_text.to_owned(),
                classification,
                file_size: length,
                text: None,
                pixel_width: None,
                pixel_height: None,
                message: "文件不是有效的 UTF-8。".to_owned(),
                line_endings: DocumentLineEndings::Unknown,
                preview_bytes: None,
            })
        }
    };
    let line_endings = DocumentLineEndingDetector::detect_text(&text);
    Ok(DocumentReadResult {
        status: DocumentReadStatus::TextReady,
        requested_path: requested_text.to_owned(),
        resolved_path: resolved_text.to_owned(),
        classification,
        file_size: length,
        text: Some(text),
        pixel_width: None,
        pixel_height: None,
        message: String::new(),
        line_endings,
        preview_bytes: None,
    })
}

fn read_image(
    requested_text: &str,
    resolved_text: &str,
    length: u64,
    classification: DocumentClassification,
    header: &[u8],
) -> DocumentReadResult {
    if length > DocumentLimits::MAXIMUM_IMAGE_BYTES {
        return DocumentReadResult {
            status: DocumentReadStatus::ImageTooLarge,
            requested_path: requested_text.to_owned(),
            resolved_path: resolved_text.to_owned(),
            classification,
            file_size: length,
            text: None,
            pixel_width: None,
            pixel_height: None,
            message: "图片超过 25 MB，已停止预览。".to_owned(),
            line_endings: DocumentLineEndings::Unknown,
            preview_bytes: None,
        };
    }
    let Some(dimensions) = ImageDimensionsReader::try_read(classification.kind, header) else {
        return DocumentReadResult {
            status: DocumentReadStatus::ImageDecodeFailed,
            requested_path: requested_text.to_owned(),
            resolved_path: resolved_text.to_owned(),
            classification,
            file_size: length,
            text: None,
            pixel_width: None,
            pixel_height: None,
            message: "无法读取图片尺寸，已停止预览。".to_owned(),
            line_endings: DocumentLineEndings::Unknown,
            preview_bytes: None,
        };
    };
    if dimensions.pixel_count() > DocumentLimits::MAXIMUM_IMAGE_PIXELS {
        return DocumentReadResult {
            status: DocumentReadStatus::ImageTooLarge,
            requested_path: requested_text.to_owned(),
            resolved_path: resolved_text.to_owned(),
            classification,
            file_size: length,
            text: None,
            pixel_width: Some(dimensions.width),
            pixel_height: Some(dimensions.height),
            message: "图片超过 2500 万解码像素，已停止预览。".to_owned(),
            line_endings: DocumentLineEndings::Unknown,
            preview_bytes: None,
        };
    }
    DocumentReadResult {
        status: DocumentReadStatus::ImageReady,
        requested_path: requested_text.to_owned(),
        resolved_path: resolved_text.to_owned(),
        classification,
        file_size: length,
        text: None,
        pixel_width: Some(dimensions.width),
        pixel_height: Some(dimensions.height),
        message: String::new(),
        line_endings: DocumentLineEndings::Unknown,
        preview_bytes: None,
    }
}

fn map_read_error(
    error: io::Error,
    requested_text: &str,
    resolved_text: &str,
    resolved: &Path,
) -> DocumentReadResult {
    match error.kind() {
        io::ErrorKind::NotFound => {
            let parent_missing = resolved
                .parent()
                .map(|parent| !parent.exists())
                .unwrap_or(false);
            let message = if parent_missing {
                "文件所在目录已不存在。"
            } else {
                "文件已被删除、重命名或替换。"
            };
            failure(
                DocumentReadStatus::Missing,
                requested_text,
                resolved_text,
                message,
            )
        }
        io::ErrorKind::PermissionDenied => failure(
            DocumentReadStatus::AccessDenied,
            requested_text,
            resolved_text,
            "没有读取此文件的权限。",
        ),
        _ => failure(
            DocumentReadStatus::AccessDenied,
            requested_text,
            resolved_text,
            "文件当前无法读取，请稍后重试。",
        ),
    }
}

fn failure(
    status: DocumentReadStatus,
    requested_text: &str,
    resolved_text: &str,
    message: &str,
) -> DocumentReadResult {
    DocumentReadResult {
        status,
        requested_path: requested_text.to_owned(),
        resolved_path: resolved_text.to_owned(),
        classification: DocumentClassification::unknown(),
        file_size: 0,
        text: None,
        pixel_width: None,
        pixel_height: None,
        message: message.to_owned(),
        line_endings: DocumentLineEndings::Unknown,
        preview_bytes: None,
    }
}

fn strip_verbatim_prefix(path: std::path::PathBuf) -> std::path::PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return std::path::PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        if rest.len() >= 3 && rest.as_bytes()[1] == b':' {
            return std::path::PathBuf::from(rest);
        }
    }
    path
}

/// 人类可读文件大小，对应 C# `FormatSize`（`0.#` 小数格式）。
pub(crate) fn format_size(bytes: u64) -> String {
    const KILOBYTE: u64 = 1024;
    const MEGABYTE: u64 = 1024 * KILOBYTE;
    if bytes >= MEGABYTE {
        format_one_decimal(bytes as f64 / MEGABYTE as f64, "MB")
    } else if bytes >= KILOBYTE {
        format_one_decimal(bytes as f64 / KILOBYTE as f64, "KB")
    } else {
        format!("{bytes} 字节")
    }
}

fn format_one_decimal(value: f64, unit: &str) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if (rounded - rounded.round()).abs() < f64::EPSILON {
        format!("{:.0} {unit}", rounded)
    } else {
        format!("{rounded:.1} {unit}")
    }
}
