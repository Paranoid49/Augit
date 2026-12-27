//! 工作区状态、改动文件与文件选择模型。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::repository::GitOperationFailureKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitChangeGroup {
    Changes,
    UnversionedFiles,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum GitChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unmerged,
    Untracked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitChangedFile {
    pub relative_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_relative_path: Option<String>,
    pub group: GitChangeGroup,
    pub kind: GitChangeKind,
    pub has_staged_changes: bool,
    pub has_working_tree_changes: bool,
    pub index_status: char,
    pub work_tree_status: char,
}

impl GitChangedFile {
    pub fn new(
        relative_path: impl Into<String>,
        original_relative_path: Option<String>,
        group: GitChangeGroup,
        kind: GitChangeKind,
        has_staged_changes: bool,
        has_working_tree_changes: bool,
    ) -> Self {
        Self {
            relative_path: relative_path.into(),
            original_relative_path,
            group,
            kind,
            has_staged_changes,
            has_working_tree_changes,
            index_status: ' ',
            work_tree_status: ' ',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusSnapshot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_branch: Option<String>,
    pub is_detached: bool,
    pub files: Vec<GitChangedFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_commit: Option<String>,
}

impl GitStatusSnapshot {
    pub fn changes(&self) -> Vec<GitChangedFile> {
        self.files
            .iter()
            .filter(|file| file.group == GitChangeGroup::Changes)
            .cloned()
            .collect()
    }

    pub fn unversioned_files(&self) -> Vec<GitChangedFile> {
        self.files
            .iter()
            .filter(|file| file.group == GitChangeGroup::UnversionedFiles)
            .cloned()
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusResult {
    pub is_success: bool,
    pub failure_kind: GitOperationFailureKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<GitStatusSnapshot>,
}

impl GitStatusResult {
    pub fn success(snapshot: GitStatusSnapshot) -> Self {
        Self {
            is_success: true,
            failure_kind: GitOperationFailureKind::None,
            error_message: None,
            snapshot: Some(snapshot),
        }
    }

    pub fn failure(
        failure_kind: GitOperationFailureKind,
        error_message: impl Into<String>,
    ) -> Self {
        debug_assert_ne!(failure_kind, GitOperationFailureKind::None);
        Self {
            is_success: false,
            failure_kind,
            error_message: Some(error_message.into()),
            snapshot: None,
        }
    }
}

/// 改动文件复选状态：已跟踪改动首次出现默认勾选，未跟踪文件默认不勾选。
///
/// 路径按大小写不敏感比较（与 Windows 文件系统和 C# 契约一致）。
#[derive(Debug, Clone, Default)]
pub struct GitFileSelection {
    selected_paths: HashMap<String, String>,
    known_paths: HashMap<String, String>,
}

impl GitFileSelection {
    pub fn new() -> Self {
        Self::default()
    }

    fn key(path: &str) -> String {
        path.to_lowercase()
    }

    /// 当前选中的原始路径集合（用于桥接层序列化）。
    pub fn selected_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.selected_paths.values().cloned().collect();
        paths.sort_by(|a, b| Self::key(a).cmp(&Self::key(b)));
        paths
    }

    pub fn is_selected(&self, relative_path: &str) -> bool {
        self.selected_paths.contains_key(&Self::key(relative_path))
    }

    pub fn set_selected(&mut self, relative_path: &str, selected: bool) {
        let key = Self::key(relative_path);
        if selected {
            self.selected_paths.insert(key, relative_path.to_owned());
        } else {
            self.selected_paths.remove(&key);
        }
    }

    pub fn set_group_selected<'a, I>(&mut self, files: I, selected: bool)
    where
        I: IntoIterator<Item = &'a GitChangedFile>,
    {
        for file in files {
            self.set_selected(&file.relative_path, selected);
        }
    }

    /// 把选择状态对齐到最新状态列表：离开列表的清除，新出现的已跟踪改动默认勾选。
    pub fn reconcile<'a, I>(&mut self, current_files: I)
    where
        I: IntoIterator<Item = &'a GitChangedFile>,
    {
        let files: Vec<&GitChangedFile> = current_files.into_iter().collect();
        let current_keys: HashMap<String, ()> = files
            .iter()
            .map(|file| (Self::key(&file.relative_path), ()))
            .collect();
        self.selected_paths
            .retain(|key, _| current_keys.contains_key(key));
        self.known_paths
            .retain(|key, _| current_keys.contains_key(key));

        for file in files {
            let key = Self::key(&file.relative_path);
            if !self.known_paths.contains_key(&key) {
                self.known_paths
                    .insert(key.clone(), file.relative_path.clone());
                if file.group == GitChangeGroup::Changes {
                    self.selected_paths.insert(key, file.relative_path.clone());
                }
            }
        }
    }
}
