//! 工作区内安全路径解析：逐段解析链接目标并保证最终仍位于工作区内。

use std::fs;
use std::path::{Path, PathBuf};

use augit_core::files::WorkspacePathRules;

use crate::files::path_util;

/// 解析工作区内已存在路径，拒绝 `..` 越界、指向工作区外的链接、失效/循环链接与缺失路径。
pub struct SafeLocalPathResolver;

impl SafeLocalPathResolver {
    pub fn resolve_within_workspace<P: AsRef<Path>, Q: AsRef<Path>>(
        workspace_root: P,
        candidate_path: Q,
    ) -> Option<String> {
        let root = path_util::full_path(workspace_root).ok()?;
        let candidate = path_util::full_path(candidate_path).ok()?;
        let root_text = root.to_string_lossy().into_owned();
        let candidate_text = candidate.to_string_lossy().into_owned();
        if !WorkspacePathRules::is_within(&root_text, &candidate_text) {
            return None;
        }
        let parts = path_util::strip_prefix_ignore_case(&root, &candidate)?;
        let mut current = root.clone();
        for part in parts {
            current.push(part);
            let metadata = fs::symlink_metadata(&current).ok()?;
            if is_reparse_point(&metadata) {
                // canonicalize 同时验证目标存在并解析整条链接/联接链；循环或失效会返回错误。
                let target = fs::canonicalize(&current).ok()?;
                let target = normalize_canonical(target);
                let target_text = target.to_string_lossy().into_owned();
                if !WorkspacePathRules::is_within(&root_text, &target_text) {
                    return None;
                }
                current = target;
            }
        }
        Some(current.to_string_lossy().into_owned())
    }

    /// 返回 `PathBuf` 的便捷包装。
    pub fn resolve_within_workspace_path<P: AsRef<Path>, Q: AsRef<Path>>(
        workspace_root: P,
        candidate_path: Q,
    ) -> Option<PathBuf> {
        Self::resolve_within_workspace(workspace_root, candidate_path).map(PathBuf::from)
    }
}

pub fn resolve_within_workspace<P: AsRef<Path>, Q: AsRef<Path>>(
    workspace_root: P,
    candidate_path: Q,
) -> Option<String> {
    SafeLocalPathResolver::resolve_within_workspace(workspace_root, candidate_path)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// `canonicalize` 在 Windows 返回 `\\?\` 前缀；比较前还原为普通绝对路径。
fn normalize_canonical(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        if rest.len() >= 3 && rest.as_bytes()[1] == b':' {
            return PathBuf::from(rest);
        }
    }
    path
}
