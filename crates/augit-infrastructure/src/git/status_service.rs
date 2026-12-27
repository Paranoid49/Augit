//! 工作区状态读取：porcelain v1 -z 稳定解析、分支与 HEAD 查询。

use std::collections::HashMap;

use augit_core::git::{
    GitChangeGroup, GitChangeKind, GitChangedFile, GitOperationFailureKind, GitRepositoryKind,
    GitRepositorySnapshot, GitRuntimeInfo, GitStatusResult, GitStatusSnapshot,
};

use super::cancel::GitCancellation;
use super::command_result::{GitCommandMode, GitCommandResult};
use super::command_runner::GitCommandRunner;
use super::paths::natural_name_compare;

#[derive(Debug, Clone)]
pub struct GitStatusService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
}

impl GitStatusService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self {
            runtime,
            runner: GitCommandRunner::with_limits(
                std::time::Duration::from_secs(30),
                16 * 1024 * 1024,
            ),
        })
    }

    pub fn with_runner(runtime: GitRuntimeInfo, runner: GitCommandRunner) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self { runtime, runner })
    }

    pub fn read<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitStatusResult {
        let Some(root) = working_tree_root(repository) else {
            return GitStatusResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Changes 只适用于具有工作区的 Git 仓库。",
            );
        };
        let executable = self.runtime.executable().expect("构造时已校验");
        let status_result = self.runner.run(
            executable,
            root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=all",
                "--renames",
            ],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !status_result.is_success() {
            return failure(&status_result);
        }
        if status_result.is_output_truncated {
            return GitStatusResult::failure(
                GitOperationFailureKind::CommandFailed,
                "Git 状态输出超过 16 MB，Changes 已停止刷新。",
            );
        }
        let Some(files) = parse_status(&status_result.standard_output) else {
            return GitStatusResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析 Git 状态，Changes 已停止刷新。",
            );
        };
        let branch_result = self.runner.run(
            executable,
            root,
            &["branch", "--show-current"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !branch_result.is_success() {
            return failure(&branch_result);
        }
        let mut branch = null_if_empty(&branch_result.standard_output);
        let mut is_detached = false;
        let head_result = self.runner.run(
            executable,
            root,
            &["rev-parse", "--verify", "HEAD"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        let mut head_commit = None;
        if head_result.is_success() {
            head_commit = null_if_empty(&head_result.standard_output);
            if branch.is_none() {
                if let Some(head) = head_commit.as_ref() {
                    let short: String = head.chars().take(12).collect();
                    branch = Some(short);
                    is_detached = true;
                }
            }
        } else if !is_unborn_head(&head_result.error_message) {
            return failure(&head_result);
        }
        GitStatusResult::success(GitStatusSnapshot {
            current_branch: branch,
            is_detached,
            files,
            head_commit,
        })
    }
}

pub(crate) fn working_tree_root(repository: &GitRepositorySnapshot) -> Option<&str> {
    if repository.kind == GitRepositoryKind::WorkingTree {
        repository
            .repository_root
            .as_deref()
            .filter(|root| !root.trim().is_empty())
    } else {
        None
    }
}

pub(crate) fn failure(result: &GitCommandResult) -> GitStatusResult {
    GitStatusResult::failure(
        result.failure_kind.normalized(),
        result.error_message.clone(),
    )
}

/// 解析 `git status --porcelain=v1 -z --renames` 输出；任何畸形记录返回 `None`。
pub fn parse_status(output: &str) -> Option<Vec<GitChangedFile>> {
    let records: Vec<&str> = output.split('\0').collect();
    let mut parsed: Vec<GitChangedFile> = Vec::new();
    let mut index = 0usize;
    while index < records.len() {
        let record = records[index];
        index += 1;
        if record.is_empty() {
            continue;
        }
        let bytes = record.as_bytes();
        if bytes.len() < 4 || bytes[2] != b' ' {
            return None;
        }
        let index_state = bytes[0] as char;
        let work_tree_state = bytes[1] as char;
        let relative_path = normalize_relative_path(&record[3..]);
        let mut original_path = None;
        if matches!(index_state, 'R' | 'C') || matches!(work_tree_state, 'R' | 'C') {
            if index >= records.len() || records[index].is_empty() {
                return None;
            }
            original_path = Some(normalize_relative_path(records[index]));
            index += 1;
        }
        let group = if index_state == '?' && work_tree_state == '?' {
            GitChangeGroup::UnversionedFiles
        } else {
            GitChangeGroup::Changes
        };
        parsed.push(GitChangedFile {
            relative_path,
            original_relative_path: original_path,
            group,
            kind: get_change_kind(index_state, work_tree_state),
            has_staged_changes: group == GitChangeGroup::Changes && index_state != ' ',
            has_working_tree_changes: group == GitChangeGroup::UnversionedFiles
                || work_tree_state != ' ',
            index_status: index_state,
            work_tree_status: work_tree_state,
        });
    }
    let mut files = merge_same_path_statuses(parsed);
    files.sort_by(|left, right| {
        left.group
            .cmp(&right.group)
            .then_with(|| {
                natural_name_compare(
                    file_name(&left.relative_path),
                    file_name(&right.relative_path),
                )
            })
            .then_with(|| {
                left.relative_path
                    .to_lowercase()
                    .cmp(&right.relative_path.to_lowercase())
                    .then_with(|| left.relative_path.cmp(&right.relative_path))
            })
    });
    Some(files)
}

fn merge_same_path_statuses(files: Vec<GitChangedFile>) -> Vec<GitChangedFile> {
    let mut merged: Vec<GitChangedFile> = Vec::new();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();
    for file in files {
        let key = file.relative_path.to_lowercase();
        let Some(&existing_index) = index_by_key.get(&key) else {
            index_by_key.insert(key, merged.len());
            merged.push(file);
            continue;
        };
        let existing = merged[existing_index].clone();
        let combined_staged = existing.has_staged_changes || file.has_staged_changes;
        let combined_working = existing.has_working_tree_changes || file.has_working_tree_changes;
        let existing_is_primary = existing.group == GitChangeGroup::Changes;
        let (primary, secondary) = if existing_is_primary {
            (existing, file)
        } else {
            (file, existing)
        };
        merged[existing_index] = GitChangedFile {
            relative_path: primary.relative_path,
            original_relative_path: primary
                .original_relative_path
                .or(secondary.original_relative_path),
            group: GitChangeGroup::Changes,
            kind: primary.kind,
            has_staged_changes: combined_staged,
            has_working_tree_changes: combined_working,
            index_status: merge_status_column(primary.index_status, secondary.index_status),
            work_tree_status: merge_status_column(
                primary.work_tree_status,
                secondary.work_tree_status,
            ),
        };
    }
    merged
}

fn merge_status_column(primary: char, secondary: char) -> char {
    if !matches!(primary, ' ' | '?') {
        return primary;
    }
    if secondary != ' ' {
        secondary
    } else {
        primary
    }
}

fn get_change_kind(index_state: char, work_tree_state: char) -> GitChangeKind {
    if index_state == '?' && work_tree_state == '?' {
        return GitChangeKind::Untracked;
    }
    if is_unmerged(index_state, work_tree_state) {
        return GitChangeKind::Unmerged;
    }
    if index_state == 'R' || work_tree_state == 'R' {
        return GitChangeKind::Renamed;
    }
    if index_state == 'C' || work_tree_state == 'C' {
        return GitChangeKind::Copied;
    }
    if index_state == 'D' || work_tree_state == 'D' {
        return GitChangeKind::Deleted;
    }
    if index_state == 'A' || work_tree_state == 'A' {
        return GitChangeKind::Added;
    }
    if index_state == 'T' || work_tree_state == 'T' {
        return GitChangeKind::TypeChanged;
    }
    GitChangeKind::Modified
}

fn is_unmerged(index_state: char, work_tree_state: char) -> bool {
    matches!(
        (index_state, work_tree_state),
        ('D', 'D') | ('A', 'U') | ('U', 'D') | ('U', 'A') | ('D', 'U') | ('A', 'A') | ('U', 'U')
    )
}

fn is_unborn_head(error_message: &str) -> bool {
    let lower = error_message.to_lowercase();
    lower.contains("needed a single revision")
        || lower.contains("unknown revision")
        || lower.contains("bad revision")
}

fn normalize_relative_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn null_if_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}
