//! 路径规范化与 Windows 风格比较辅助。
//!
//! 这里只补齐操作系统路径层的事实（绝对路径、结尾分隔符、大小写不敏感比较），
//! 工作区越界与隐藏项等领域规则由 `augit-core` 负责。

use std::io;
use std::path::{Path, PathBuf};

/// 将路径转换为绝对路径并去掉多余结尾分隔符；不会访问文件系统，也不解析符号链接。
pub fn full_path<P: AsRef<Path>>(path: P) -> io::Result<PathBuf> {
    let path = path.as_ref();
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "路径不能为空。",
        ));
    }
    if let Some(text) = path.to_str() {
        if let Some(normalized) = augit_core::files::WorkspacePathRules::normalize_path(text) {
            return Ok(trim_trailing_separators(PathBuf::from(normalized)));
        }
    }
    let absolute = std::path::absolute(path)?;
    if let Some(text) = absolute.to_str() {
        if let Some(normalized) = augit_core::files::WorkspacePathRules::normalize_path(text) {
            return Ok(trim_trailing_separators(PathBuf::from(normalized)));
        }
    }
    Ok(trim_trailing_separators(absolute))
}

/// 判断文件系统元数据是否带重解析点（符号链接、目录联接等）。
pub fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// 去掉根目录以外的结尾分隔符，保持 `C:\` 或 UNC 根不变。
pub fn trim_trailing_separators(mut path: PathBuf) -> PathBuf {
    while path.parent().is_some() {
        let ends_with_separator = path
            .as_os_str()
            .to_string_lossy()
            .chars()
            .last()
            .is_some_and(|character| character == '\\' || character == '/');
        if !ends_with_separator {
            break;
        }
        let Some(parent) = path.parent() else {
            break;
        };
        let next = parent.to_path_buf();
        if next.as_os_str() == path.as_os_str() {
            break;
        }
        path = next;
    }
    path
}

/// 不区分大小写比较两个路径的文本表示。
pub fn eq_ignore_case(left: &Path, right: &Path) -> bool {
    left.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
        || left.as_os_str().to_string_lossy().to_lowercase()
            == right.as_os_str().to_string_lossy().to_lowercase()
}

/// 与 `StringComparer.OrdinalIgnoreCase` 等价的字符串比较。
pub fn eq_str_ignore_case(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right) || left.to_lowercase() == right.to_lowercase()
}

/// 判断 `candidate` 是否位于 `root` 之内（包含 root 本身）。
pub fn is_within_path(root: &Path, candidate: &Path) -> bool {
    let root_text = root.as_os_str().to_string_lossy().to_lowercase();
    let candidate_text = candidate.as_os_str().to_string_lossy().to_lowercase();
    let root_trimmed = root_text.trim_end_matches(['\\', '/']);
    let candidate_trimmed = candidate_text.trim_end_matches(['\\', '/']);
    if root_trimmed == candidate_trimmed {
        return true;
    }
    let Some(rest) = candidate_text.strip_prefix(root_trimmed) else {
        return false;
    };
    rest.starts_with('\\') || rest.starts_with('/')
}

/// 返回 `directory` 相对于 `root` 的路径分量；位于 root 之外时返回 `None`。
pub fn strip_prefix_ignore_case(root: &Path, directory: &Path) -> Option<Vec<String>> {
    let root_components: Vec<String> = root
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let directory_components: Vec<String> = directory
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    if directory_components.len() < root_components.len()
        || directory_components[..root_components.len()] != root_components[..]
    {
        return None;
    }
    let original_remaining: Vec<String> = directory
        .components()
        .skip(root_components.len())
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some(original_remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn within_checks_separator_boundary() {
        let root = Path::new(r"C:\Repo");
        assert!(is_within_path(root, Path::new(r"c:\repo\src\a.rs")));
        assert!(is_within_path(root, Path::new(r"C:\Repo")));
        assert!(!is_within_path(root, Path::new(r"C:\Repository\a.rs")));
    }

    #[test]
    fn full_path_normalizes_lexical_segments_and_relative_paths() {
        let normalized = full_path(r"C:\repo\sub\..\file.txt").unwrap();
        assert_eq!(normalized.to_string_lossy(), r"C:\repo\file.txt");
        let current = std::env::current_dir().unwrap();
        let relative = full_path(".").unwrap();
        assert!(eq_ignore_case(&relative, &current));
        assert!(full_path("").is_err());
    }
}
