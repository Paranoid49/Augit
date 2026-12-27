//! 只读文档读取测试：编码、换行、预览、图片尺寸/负载与路径边界。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use augit_core::documents::{
    DocumentKind, DocumentLimits, DocumentLineEndings, DocumentReadStatus, DocumentTextEncoding,
};
use augit_infrastructure::documents::ReadOnlyDocumentService;
use augit_infrastructure::files::path_util;
use tempfile::tempdir;

fn write_bytes(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn reads_utf8_bom_markdown_without_modifying_file() {
    let temp = tempdir().unwrap();
    let mut original = vec![0xEF, 0xBB, 0xBF];
    original.extend_from_slice("# 标题".as_bytes());
    let path = write_bytes(temp.path(), "说明.md", &original);

    let result = ReadOnlyDocumentService::read(temp.path(), &path);
    assert_eq!(result.status, DocumentReadStatus::TextReady);
    assert_eq!(result.classification.kind, DocumentKind::Markdown);
    assert_eq!(
        result.classification.text_encoding,
        DocumentTextEncoding::Utf8
    );
    assert_eq!(result.text.as_deref(), Some("# 标题"));
    assert_eq!(result.line_endings, DocumentLineEndings::None);
    assert_eq!(result.message, "");
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn reads_utf16le_bom_sql_and_bomless_utf16_unknown_extension() {
    let temp = tempdir().unwrap();
    let sql = "-- 迁移脚本\r\nCREATE TABLE users (id BIGINT);\r\n";
    let mut content = vec![0xFF, 0xFE];
    for unit in sql.encode_utf16() {
        content.extend_from_slice(&unit.to_le_bytes());
    }
    let path = write_bytes(temp.path(), "R_2026_M1028_ops.sql", &content);
    let result = ReadOnlyDocumentService::read(temp.path(), &path);
    assert_eq!(result.status, DocumentReadStatus::TextReady);
    assert_eq!(result.classification.kind, DocumentKind::Text);
    assert_eq!(
        result.classification.text_encoding,
        DocumentTextEncoding::Utf16Le
    );
    assert_eq!(result.text.as_deref(), Some(sql));
    assert_eq!(result.line_endings, DocumentLineEndings::CrLf);
    assert_eq!(fs::read(&path).unwrap(), content);

    let bomless_sql = "CREATE TABLE users (id BIGINT);\r\n";
    let mut bomless = Vec::new();
    for unit in bomless_sql.encode_utf16() {
        bomless.extend_from_slice(&unit.to_le_bytes());
    }
    let bomless_path = write_bytes(temp.path(), "migration.unknown", &bomless);
    let bomless_result = ReadOnlyDocumentService::read(temp.path(), &bomless_path);
    assert_eq!(bomless_result.status, DocumentReadStatus::TextReady);
    assert_eq!(bomless_result.classification.kind, DocumentKind::Text);
    assert_eq!(
        bomless_result.classification.text_encoding,
        DocumentTextEncoding::Utf16Le
    );
    assert_eq!(bomless_result.text.as_deref(), Some(bomless_sql));
}

#[test]
fn invalid_utf8_returns_stable_error_without_text() {
    let temp = tempdir().unwrap();
    let path = write_bytes(temp.path(), "invalid.txt", &[0xC3, 0x28]);
    let result = ReadOnlyDocumentService::read(temp.path(), &path);
    assert_eq!(result.status, DocumentReadStatus::InvalidUtf8);
    assert_eq!(result.message, "文件不是有效的 UTF-8。");
    assert!(result.text.is_none());
    assert_eq!(result.line_endings, DocumentLineEndings::Unknown);
    assert!(result.pixel_width.is_none());
}

#[test]
fn gif_and_nul_binary_only_return_summary() {
    let temp = tempdir().unwrap();
    let gif = write_bytes(temp.path(), "animation.gif", b"GIF89a");
    let gif_result = ReadOnlyDocumentService::read(temp.path(), &gif);
    assert_eq!(gif_result.status, DocumentReadStatus::BinarySummary);
    assert_eq!(gif_result.classification.kind, DocumentKind::Gif);
    assert_eq!(gif_result.line_endings, DocumentLineEndings::Unknown);
    assert!(gif_result.text.is_none());
    assert!(gif_result.message.contains("二进制摘要"));

    let binary = write_bytes(temp.path(), "data.bin", b"abc\0def");
    let binary_result = ReadOnlyDocumentService::read(temp.path(), &binary);
    assert_eq!(binary_result.status, DocumentReadStatus::BinarySummary);
    assert_eq!(binary_result.classification.kind, DocumentKind::Binary);
    assert!(binary_result.text.is_none());
}

#[test]
fn detects_line_endings_beyond_header() {
    let temp = tempdir().unwrap();
    let cases = [
        ("\r\n", DocumentLineEndings::CrLf),
        ("\r", DocumentLineEndings::Cr),
        ("\n", DocumentLineEndings::Lf),
        ("\r\n\n", DocumentLineEndings::Mixed),
    ];
    for (index, (ending, expected)) in cases.into_iter().enumerate() {
        let path = temp.path().join(format!("format-{index}.json"));
        let content = format!("{} {}{{\"示例\":1}}", " ".repeat(65_536), ending);
        fs::write(&path, &content).unwrap();
        let result = ReadOnlyDocumentService::read(temp.path(), &path);
        assert_eq!(result.status, DocumentReadStatus::TextReady, "{ending:?}");
        assert_eq!(result.line_endings, expected, "ending {ending:?}");
        assert_eq!(result.text.as_deref(), Some(content.as_str()));
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
    }
}

#[test]
fn png_dimensions_and_data_payload_are_available_for_image_ready() {
    let temp = tempdir().unwrap();
    let content: [u8; 24] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x03,
    ];
    let path = write_bytes(temp.path(), "image.png", &content);
    let result = ReadOnlyDocumentService::read(temp.path(), &path);
    assert_eq!(result.status, DocumentReadStatus::ImageReady);
    assert_eq!(result.classification.kind, DocumentKind::Png);
    assert_eq!(result.pixel_width, Some(2));
    assert_eq!(result.pixel_height, Some(3));
    assert!(result.text.is_none());
    assert_eq!(result.line_endings, DocumentLineEndings::Unknown);

    let payload = ReadOnlyDocumentService::read_with_data(temp.path(), &path);
    assert_eq!(payload.status, DocumentReadStatus::ImageReady);
    assert_eq!(payload.mime.as_deref(), Some("image/png"));
    assert_eq!(payload.data.as_deref(), Some(content.as_slice()));
    let data_url = payload.data_url.as_deref().unwrap();
    assert!(data_url.starts_with("data:image/png;base64,"), "{data_url}");
    let json = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["status"], "ImageReady");
    assert_eq!(json["dataUrl"].as_str(), Some(data_url));
    assert_eq!(json["pixelWidth"], 2);
    assert!(json.get("data").is_none());
}

#[test]
fn malformed_image_and_pixel_or_size_overflow_do_not_enter_preview() {
    let temp = tempdir().unwrap();
    let malformed = write_bytes(
        temp.path(),
        "malformed.png",
        &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
    );
    let malformed_result = ReadOnlyDocumentService::read(temp.path(), &malformed);
    assert_eq!(
        malformed_result.status,
        DocumentReadStatus::ImageDecodeFailed
    );
    assert!(malformed_result.pixel_width.is_none());

    let pixels = write_bytes(
        temp.path(),
        "too-many-pixels.png",
        &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x13, 0x89, 0x00, 0x00, 0x13, 0x88,
        ],
    );
    let pixels_result = ReadOnlyDocumentService::read(temp.path(), &pixels);
    assert_eq!(pixels_result.status, DocumentReadStatus::ImageTooLarge);
    assert_eq!(pixels_result.pixel_width, Some(5001));
    assert_eq!(pixels_result.pixel_height, Some(5000));
    assert!(pixels_result.message.contains("2500 万"));

    let huge = temp.path().join("huge.png");
    let mut file = File::create(&huge).unwrap();
    file.write_all(&[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    ])
    .unwrap();
    file.set_len(DocumentLimits::MAXIMUM_IMAGE_BYTES + 1)
        .unwrap();
    drop(file);
    let huge_result = ReadOnlyDocumentService::read(temp.path(), &huge);
    assert_eq!(huge_result.status, DocumentReadStatus::ImageTooLarge);
    assert_eq!(
        huge_result.file_size,
        DocumentLimits::MAXIMUM_IMAGE_BYTES + 1
    );
    assert!(huge_result.pixel_width.is_none());
    assert!(huge_result.message.contains("25 MB"));
}

#[test]
fn text_over_content_load_limit_returns_bounded_read_only_preview() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("large.txt");
    {
        let mut file = File::create(&path).unwrap();
        let block = vec![b'a'; 1024 * 1024];
        for _ in 0..20 {
            file.write_all(&block).unwrap();
        }
        file.write_all(b"TAIL").unwrap();
    }
    let result = ReadOnlyDocumentService::read(temp.path(), &path);
    assert_eq!(result.status, DocumentReadStatus::TextPreview);
    assert_eq!(
        result.preview_bytes,
        Some(DocumentLimits::DEFAULT_PREVIEW_BYTES)
    );
    let text = result.text.as_ref().expect("preview text");
    assert_eq!(text.len() as u64, DocumentLimits::DEFAULT_PREVIEW_BYTES);
    assert!(!text.contains("TAIL"));
    assert!(result.message.contains("只读预览"));
    assert_eq!(
        result.file_size,
        DocumentLimits::DEFAULT_CONTENT_LOAD_BYTES + 4
    );
    assert_eq!(result.line_endings, DocumentLineEndings::None);
    assert_eq!(result.classification.kind, DocumentKind::Text);
}

#[test]
fn preview_truncation_falls_on_complete_utf8_character_boundary() {
    let temp = tempdir().unwrap();
    let path = temp.path().join("boundary.txt");
    let filler = (DocumentLimits::DEFAULT_PREVIEW_BYTES - 1) as usize;
    {
        let mut file = File::create(&path).unwrap();
        file.write_all(&vec![b'a'; filler]).unwrap();
        file.write_all("中".as_bytes()).unwrap();
        let remaining = DocumentLimits::DEFAULT_CONTENT_LOAD_BYTES + 1 - filler as u64 - 3;
        file.write_all(&vec![b'b'; remaining as usize]).unwrap();
    }
    let result = ReadOnlyDocumentService::read(temp.path(), &path);
    assert_eq!(result.status, DocumentReadStatus::TextPreview);
    let text = result.text.unwrap();
    assert_eq!(text.len(), filler);
    assert!(!text.contains('\u{FFFD}'));
}

#[test]
fn rejects_outside_requests_and_sibling_prefix_paths() {
    let temp = tempdir().unwrap();
    let workspace = temp.path().join("ws");
    let sibling = temp.path().join("ws-other");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&sibling).unwrap();
    let outside = write_bytes(&sibling, "outside.txt", "外部".as_bytes());

    let outside_result = ReadOnlyDocumentService::read(&workspace, &outside);
    assert_eq!(outside_result.status, DocumentReadStatus::UnsafeTarget);
    assert!(outside_result.text.is_none());

    let missing_result = ReadOnlyDocumentService::read(&workspace, workspace.join("gone.txt"));
    assert_eq!(missing_result.status, DocumentReadStatus::Missing);
}

#[cfg(windows)]
#[test]
fn file_symlink_to_fixed_local_outside_target_is_readable_but_broken_link_is_rejected() {
    use std::os::windows::fs::symlink_file;

    struct LinkGuard(PathBuf);
    impl Drop for LinkGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    let temp = tempdir().unwrap();
    let workspace = temp.path().join("ws");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let target = outside.join("target.txt");
    fs::write(&target, "symlink target content").unwrap();
    let link = workspace.join("target-link.txt");
    if symlink_file(&target, &link).is_err() {
        // 当前账户没有创建符号链接权限时不伪造通过；目录联接测试覆盖同源安全路径逻辑。
        return;
    }
    let _guard = LinkGuard(link.clone());

    let result = ReadOnlyDocumentService::read(&workspace, &link);
    assert_eq!(result.status, DocumentReadStatus::TextReady);
    assert_eq!(result.text.as_deref(), Some("symlink target content"));
    // Windows 可能把临时目录的 8.3 短名解析成账户长名；两边都 canonicalize 后比较真实目标。
    assert_eq!(
        fs::canonicalize(&result.resolved_path).unwrap(),
        fs::canonicalize(&target).unwrap()
    );

    let broken = workspace.join("broken-link.txt");
    let missing_target = outside.join("missing-target.txt");
    if symlink_file(&missing_target, &broken).is_ok() {
        let _broken_guard = LinkGuard(broken.clone());
        let broken_result = ReadOnlyDocumentService::read(&workspace, &broken);
        assert_eq!(broken_result.status, DocumentReadStatus::UnsafeTarget);
        assert!(broken_result.text.is_none());
    }
}
