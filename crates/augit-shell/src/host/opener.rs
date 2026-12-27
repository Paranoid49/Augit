//! “打开工作区”的决策：同目录聚焦当前窗口，已有窗口则激活，否则启动新窗口。
//! 决策与副作用分离，激活与启动由调用方注入，便于在没有窗口和进程时覆盖四种结果。

use std::path::{Path, PathBuf};

use crate::options::full_path;

/// 打开工作区的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceOpenOutcome {
    /// 请求的目录就是当前窗口的工作区。
    Current,
    /// 该目录已有 Augit 窗口，已激活它。
    Activated,
    /// 已为该目录启动新的 Augit 窗口。
    Launched,
    /// 请求无效或无法打开。
    Invalid,
}

/// 打开工作区的决策结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceOpenResult {
    pub outcome: WorkspaceOpenOutcome,
    pub reason: Option<String>,
}

impl WorkspaceOpenResult {
    fn new(outcome: WorkspaceOpenOutcome, reason: Option<String>) -> Self {
        Self { outcome, reason }
    }
}

/// 使用调用方提供的目录验证、激活与启动回调执行决策。
pub fn open_with<V, A, L>(
    current_workspace_root: impl AsRef<Path>,
    requested_path: impl AsRef<Path>,
    validate: V,
    try_activate: A,
    launch: L,
) -> WorkspaceOpenResult
where
    V: FnOnce(&Path) -> bool,
    A: FnOnce(&str) -> bool,
    L: FnOnce(&str) -> bool,
{
    let requested = requested_path.as_ref();
    if requested.as_os_str().is_empty() || !validate(requested) {
        return WorkspaceOpenResult::new(
            WorkspaceOpenOutcome::Invalid,
            Some("目录不存在或不是可访问的本地目录。".to_owned()),
        );
    }
    let full = normalized_for_compare(requested);
    let current = normalized_for_compare(&full_path(current_workspace_root.as_ref()));
    if full.to_string_lossy().to_lowercase() == current.to_string_lossy().to_lowercase() {
        return WorkspaceOpenResult::new(WorkspaceOpenOutcome::Current, None);
    }
    let full_text = full.to_string_lossy().into_owned();
    if try_activate(&full_text) {
        return WorkspaceOpenResult::new(WorkspaceOpenOutcome::Activated, None);
    }
    if launch(&full_text) {
        WorkspaceOpenResult::new(WorkspaceOpenOutcome::Launched, None)
    } else {
        WorkspaceOpenResult::new(
            WorkspaceOpenOutcome::Invalid,
            Some("无法为该目录启动新窗口。".to_owned()),
        )
    }
}

fn normalized_for_compare(path: &Path) -> PathBuf {
    let mut full = full_path(path);
    let root = full.parent().is_none();
    if !root {
        let text = full.to_string_lossy().to_string();
        let trimmed = text.trim_end_matches(['\\', '/']);
        if !trimmed.is_empty() && trimmed.len() < text.len() {
            full = PathBuf::from(trimmed);
        }
    }
    full
}

/// 默认目录验证（固定本机目录、存在且可访问）。基础设施的权威验证就绪后由主程序注入。
pub fn validate_local_workspace(requested: &Path) -> bool {
    if requested.as_os_str().is_empty() {
        return false;
    }
    let text = requested.to_string_lossy();
    if text.trim().is_empty() || text.starts_with(r"\\") {
        return false;
    }
    let full = full_path(requested);
    if !full.is_absolute() || !full.is_dir() {
        return false;
    }
    #[cfg(windows)]
    {
        let root = full.ancestors().last().unwrap_or(full.as_path());
        if matches!(root.to_string_lossy().chars().next(), Some('\\')) {
            return false;
        }
        // 仅允许固定盘：读取驱动器类型，失败时按不可用处理。
        if !is_fixed_drive_root(root) {
            return false;
        }
    }
    std::fs::read_dir(&full).is_ok()
}

#[cfg(windows)]
fn is_fixed_drive_root(root: &Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;

    const DRIVE_FIXED: u32 = 3;
    let text = root.to_string_lossy();
    let normalized = if text.starts_with(r"\\?\") {
        &text[4..]
    } else {
        text.as_ref()
    };
    let mut wide: Vec<u16> = normalized.encode_utf16().collect();
    if !wide
        .last()
        .is_some_and(|unit| *unit == b'\\' as u16 || *unit == b'/' as u16)
    {
        wide.push(b'\\' as u16);
    }
    wide.push(0);
    unsafe { GetDriveTypeW(PCWSTR::from_raw(wide.as_ptr())) == DRIVE_FIXED }
}

#[cfg(not(windows))]
fn is_fixed_drive_root(_root: &Path) -> bool {
    true
}

/// 执行实际激活与启动的决策入口。
pub fn open(
    current_workspace_root: impl AsRef<Path>,
    requested_path: impl AsRef<Path>,
    try_activate: impl FnOnce(&str) -> bool,
    launch: impl FnOnce(&str) -> bool,
) -> WorkspaceOpenResult {
    open_with(
        current_workspace_root,
        requested_path,
        validate_local_workspace,
        try_activate,
        launch,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn invalid_directory_reports_invalid_without_side_effects() {
        let called = Cell::new(false);
        let result = open_with(
            r"D:\current",
            r"D:\missing",
            |_| false,
            |_| {
                called.set(true);
                true
            },
            |_| {
                called.set(true);
                true
            },
        );
        assert_eq!(result.outcome, WorkspaceOpenOutcome::Invalid);
        assert_eq!(
            result.reason.as_deref(),
            Some("目录不存在或不是可访问的本地目录。")
        );
        assert!(!called.get());
    }

    #[test]
    fn same_directory_is_current_case_insensitively() {
        let result = open_with(
            r"D:\Repo",
            r"d:\repo",
            |_| true,
            |_| panic!("不应激活"),
            |_| panic!("不应启动"),
        );
        assert_eq!(result.outcome, WorkspaceOpenOutcome::Current);
        assert!(result.reason.is_none());
    }

    #[test]
    fn existing_window_is_activated_before_launching() {
        let activated = Cell::new(None::<String>);
        let result = open_with(
            r"D:\repo-a",
            r"D:\repo-b\\",
            |_| true,
            |path| {
                activated.set(Some(path.to_owned()));
                true
            },
            |_| panic!("已激活时不应启动"),
        );
        assert_eq!(result.outcome, WorkspaceOpenOutcome::Activated);
        assert_eq!(activated.take().as_deref(), Some(r"D:\repo-b"));
    }

    #[test]
    fn launches_new_window_when_not_registered() {
        let launched = Cell::new(None::<String>);
        let result = open_with(
            r"D:\repo-a",
            r"D:\repo-b",
            |_| true,
            |_| false,
            |path| {
                launched.set(Some(path.to_owned()));
                true
            },
        );
        assert_eq!(result.outcome, WorkspaceOpenOutcome::Launched);
        assert_eq!(launched.take().as_deref(), Some(r"D:\repo-b"));
    }

    #[test]
    fn launch_failure_is_invalid_with_reason() {
        let result = open_with(r"D:\repo-a", r"D:\repo-b", |_| true, |_| false, |_| false);
        assert_eq!(result.outcome, WorkspaceOpenOutcome::Invalid);
        assert_eq!(result.reason.as_deref(), Some("无法为该目录启动新窗口。"));
    }
}
