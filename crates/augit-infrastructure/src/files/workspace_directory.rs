//! 本机工作区根目录校验与单层目录枚举。

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::Path;

use augit_core::files::{NaturalNameComparer, WorkspaceEntry, WorkspacePathRules};
use serde::{Deserialize, Serialize};

use crate::files::path_util;

/// 工作区根目录校验结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceValidationResult {
    pub is_valid: bool,
    pub full_path: Option<String>,
    pub error_message: Option<String>,
}

impl WorkspaceValidationResult {
    pub fn valid(full_path: String) -> Self {
        Self {
            is_valid: true,
            full_path: Some(full_path),
            error_message: None,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            is_valid: false,
            full_path: None,
            error_message: Some(message.into()),
        }
    }
}

/// 工作区目录服务：校验固定本地磁盘根目录，列出目录并识别符号链接/联接。
pub struct WorkspaceDirectoryService;

impl WorkspaceDirectoryService {
    /// 校验路径是非空、存在且位于本机固定磁盘上的目录。
    pub fn validate_root<P: AsRef<Path>>(path: P) -> WorkspaceValidationResult {
        let raw = path.as_ref();
        let raw_text = raw.to_string_lossy();
        if raw_text.trim().is_empty() {
            return WorkspaceValidationResult::invalid("请选择本地目录。");
        }
        let full = match path_util::full_path(raw) {
            Ok(full) => full,
            Err(_) => return WorkspaceValidationResult::invalid("目录路径无效或无法访问。"),
        };
        if !full.is_dir() {
            return WorkspaceValidationResult::invalid("目录不存在或无法访问。");
        }
        if !Self::is_fixed_local_path(&full) {
            return WorkspaceValidationResult::invalid("Augit 只支持本机固定磁盘上的目录。");
        }
        WorkspaceValidationResult::valid(full.to_string_lossy().into_owned())
    }

    /// 枚举单层子项：隐藏 `.git`，目录优先，再按自然名称排序。
    /// 目录符号链接/联接保留为目录条目且 `can_expand = false`，不会递归。
    pub fn enumerate_children<P: AsRef<Path>>(
        directory_path: P,
    ) -> io::Result<Vec<WorkspaceEntry>> {
        let directory = directory_path.as_ref();
        if directory.as_os_str().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "目录路径不能为空。",
            ));
        }
        let full_directory = path_util::full_path(directory)?;
        let iterator = fs::read_dir(&full_directory)?;
        let mut entries: Vec<WorkspaceEntry> = Vec::new();
        for child in iterator.flatten() {
            let name = child.file_name().to_string_lossy().into_owned();
            if name.is_empty() {
                continue;
            }
            let full_path = full_directory.join(&name);
            let full_text = full_path.to_string_lossy().into_owned();
            if WorkspacePathRules::is_hidden_git_entry(&full_text) {
                continue;
            }
            let metadata = match fs::symlink_metadata(&full_path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            let (is_directory, is_reparse_point) = attributes_of(&metadata);
            entries.push(WorkspaceEntry::new(
                name,
                full_text,
                is_directory,
                is_reparse_point,
                is_directory && !is_reparse_point,
            ));
        }
        entries.sort_by(|left, right| compare_entries(left, right));
        Ok(entries)
    }

    /// 仅接受驱动器根位于 `GetDriveTypeW == DRIVE_FIXED` 的本机路径；UNC/网络路径直接拒绝。
    pub fn is_fixed_local_path(full_path: &Path) -> bool {
        let text = full_path.as_os_str().to_string_lossy();
        if text.starts_with("\\\\") || text.starts_with("//") {
            return false;
        }
        #[cfg(windows)]
        {
            use windows::core::PCWSTR;
            use windows::Win32::Storage::FileSystem::GetDriveTypeW;

            let Some(root) = drive_root(full_path) else {
                return false;
            };
            let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
            const DRIVE_FIXED: u32 = 3;
            unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) == DRIVE_FIXED }
        }
        #[cfg(not(windows))]
        {
            full_path.is_absolute()
        }
    }
}

/// 自由函数别名，供不关心类型名的方法式调用。
pub fn validate_root<P: AsRef<Path>>(path: P) -> WorkspaceValidationResult {
    WorkspaceDirectoryService::validate_root(path)
}

/// 自由函数别名，失败时返回 `io::Error`。
pub fn enumerate_children<P: AsRef<Path>>(directory_path: P) -> io::Result<Vec<WorkspaceEntry>> {
    WorkspaceDirectoryService::enumerate_children(directory_path)
}

fn compare_entries(left: &WorkspaceEntry, right: &WorkspaceEntry) -> Ordering {
    match (right.is_directory, left.is_directory) {
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => NaturalNameComparer::compare(&left.name, &right.name),
    }
}

#[cfg(windows)]
fn attributes_of(metadata: &fs::Metadata) -> (bool, bool) {
    use std::os::windows::fs::MetadataExt;
    let attributes = metadata.file_attributes();
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    (
        attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0,
    )
}

#[cfg(not(windows))]
fn attributes_of(metadata: &fs::Metadata) -> (bool, bool) {
    (metadata.is_dir(), metadata.file_type().is_symlink())
}

#[cfg(windows)]
fn drive_root(path: &Path) -> Option<String> {
    let text = path.as_os_str().to_string_lossy();
    let mut chars = text.chars();
    let letter = chars.next()?;
    if !letter.is_ascii_alphabetic() || chars.next()? != ':' {
        return None;
    }
    Some(format!("{letter}:\\"))
}
