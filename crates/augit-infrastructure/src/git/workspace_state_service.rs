//! Stash、Reset 与回滚：只通过本机 Git 改写引用/索引/工作区，回收站删除可注入。

use std::path::Path;
use std::sync::Arc;

use augit_core::git::{
    GitActionResult, GitChangeGroup, GitChangeKind, GitChangedFile, GitComparisonDocument,
    GitDiffContentStatus, GitOperationFailureKind, GitRepositoryKind, GitRepositorySnapshot,
    GitResetMode, GitRuntimeInfo, GitStashContentResult, GitStashFileInfo, GitStashFilesResult,
    GitStashInfo, GitStashListResult,
};
use chrono::DateTime;

use super::cancel::{GitCancellation, NoCancellation};
use super::command_result::{GitCommandMode, GitCommandResult};
use super::command_runner::GitCommandRunner;
use super::diff_service::is_binary_patch;
use super::paths::normalize_relative_path;
use super::recycle::{move_to_recycle_bin, RecycleMove};
use super::status_service::GitStatusService;

const FIELD_SEPARATOR: char = '\x1f';
const MAXIMUM_STASH_OUTPUT_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone)]
pub struct GitWorkspaceStateService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
    content_runner: GitCommandRunner,
    status_service: GitStatusService,
    move_to_recycle_bin: RecycleMove,
}

impl std::fmt::Debug for GitWorkspaceStateService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitWorkspaceStateService")
            .field("runtime", &self.runtime)
            .field("runner", &self.runner)
            .field("content_runner", &self.content_runner)
            .finish_non_exhaustive()
    }
}

impl GitWorkspaceStateService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        let runner =
            GitCommandRunner::with_limits(std::time::Duration::from_secs(30), 8 * 1024 * 1024);
        let content_runner = GitCommandRunner::with_limits(
            std::time::Duration::from_secs(30),
            MAXIMUM_STASH_OUTPUT_BYTES,
        );
        let status_service = GitStatusService::new(runtime.clone())?;
        Self::with_components(
            runtime,
            runner,
            content_runner,
            status_service,
            Arc::new(move_to_recycle_bin),
        )
    }

    pub fn with_components(
        runtime: GitRuntimeInfo,
        runner: GitCommandRunner,
        content_runner: GitCommandRunner,
        status_service: GitStatusService,
        move_to_recycle_bin: RecycleMove,
    ) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self {
            runtime,
            runner,
            content_runner,
            status_service,
            move_to_recycle_bin,
        })
    }

    pub fn read_stashes<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitStashListResult {
        let Some(root) = workspace_root(repository) else {
            return GitStashListResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "本地状态管理只适用于具有工作区的 Git 仓库。",
            );
        };
        let format = format!(
            "--format=%gd{FS}%H{FS}%P{FS}%aI{FS}%s",
            FS = FIELD_SEPARATOR
        );
        let result = self.run_with(
            &self.runner,
            root,
            &["stash", "list", &format],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return GitStashListResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        if result.is_output_truncated {
            return GitStashListResult::failure(
                GitOperationFailureKind::CommandFailed,
                "Stash 列表超过 8 MB，已停止读取。",
            );
        }
        let Some(stashes) = parse_stashes(&result.standard_output) else {
            return GitStashListResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析 Stash 列表。",
            );
        };
        GitStashListResult::success(stashes)
    }

    pub fn read_stash_content<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        stash_reference: &str,
        cancel: &C,
    ) -> GitStashContentResult {
        let Some(root) = workspace_root(repository) else {
            return GitStashContentResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "本地状态管理只适用于具有工作区的 Git 仓库。",
            );
        };
        if !is_stash_reference(stash_reference) {
            return GitStashContentResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Stash 引用无效。",
            );
        }
        let result = self.run_with(
            &self.content_runner,
            root,
            &[
                "-c",
                "core.quotePath=false",
                "stash",
                "show",
                "--patch",
                "--include-untracked",
                "--no-ext-diff",
                "--no-textconv",
                stash_reference,
            ],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return GitStashContentResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        let status = if result.is_output_truncated {
            GitDiffContentStatus::OutputTooLarge
        } else if is_binary_patch(&result.standard_output) {
            GitDiffContentStatus::Binary
        } else {
            GitDiffContentStatus::Ready
        };
        GitStashContentResult::success(GitComparisonDocument {
            status,
            base_revision: format!("{stash_reference}^"),
            target_revision: Some(stash_reference.to_owned()),
            relative_path: None,
            unified_patch: if status == GitDiffContentStatus::Ready {
                Some(result.standard_output)
            } else {
                None
            },
        })
    }

    pub fn read_stash_files<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        stash_reference: &str,
        cancel: &C,
    ) -> GitStashFilesResult {
        let Some(root) = workspace_root(repository) else {
            return GitStashFilesResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "本地状态管理只适用于具有工作区的 Git 仓库。",
            );
        };
        if !is_stash_reference(stash_reference) {
            return GitStashFilesResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Stash 引用无效。",
            );
        }
        let result = self.run_with(
            &self.content_runner,
            root,
            &[
                "-c",
                "core.quotePath=false",
                "stash",
                "show",
                "--name-status",
                "--include-untracked",
                "-z",
                stash_reference,
            ],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return GitStashFilesResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        if result.is_output_truncated {
            return GitStashFilesResult::failure(
                GitOperationFailureKind::CommandFailed,
                "Stash 文件列表超过上限，已停止读取。",
            );
        }
        let fields: Vec<&str> = result.standard_output.split('\0').collect();
        let mut files = Vec::new();
        let mut index = 0usize;
        while index + 1 < fields.len() {
            let status = fields[index].trim();
            let path = fields[index + 1];
            index += 2;
            if status.is_empty() || path.is_empty() {
                continue;
            }
            if let Some(first) = status.chars().next() {
                files.push(GitStashFileInfo {
                    path: path.replace('\\', "/"),
                    status: first.to_string(),
                });
            }
        }
        GitStashFilesResult::success(files)
    }

    pub fn stash<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        message: Option<&str>,
        include_untracked: bool,
        cancel: &C,
    ) -> GitActionResult {
        self.stash_with_options(repository, message, include_untracked, false, cancel)
    }

    pub fn stash_with_options<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        message: Option<&str>,
        include_untracked: bool,
        keep_index: bool,
        cancel: &C,
    ) -> GitActionResult {
        if workspace_root(repository).is_none() {
            return invalid_action("本地状态管理只适用于具有工作区的 Git 仓库。");
        }
        let mut arguments: Vec<String> = vec!["stash".to_owned(), "push".to_owned()];
        if include_untracked {
            arguments.push("--include-untracked".to_owned());
        }
        if keep_index {
            arguments.push("--keep-index".to_owned());
        }
        if let Some(message) = message.filter(|value| !value.trim().is_empty()) {
            arguments.push("--message".to_owned());
            arguments.push(message.to_owned());
        }
        self.run_mutation(repository, &arguments, cancel)
    }

    pub fn unstash<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        stash_reference: &str,
        keep_stash: bool,
        cancel: &C,
    ) -> GitActionResult {
        if !is_stash_reference(stash_reference) {
            return invalid_action("Stash 引用无效。");
        }
        self.run_mutation(
            repository,
            &[
                "stash".to_owned(),
                if keep_stash { "apply" } else { "pop" }.to_owned(),
                "--index".to_owned(),
                stash_reference.to_owned(),
            ],
            cancel,
        )
    }

    pub fn delete_stash<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        stash_reference: &str,
        cancel: &C,
    ) -> GitActionResult {
        if !is_stash_reference(stash_reference) {
            return invalid_action("Stash 引用无效。");
        }
        self.run_mutation(
            repository,
            &[
                "stash".to_owned(),
                "drop".to_owned(),
                stash_reference.to_owned(),
            ],
            cancel,
        )
    }

    pub fn reset<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        target_revision: &str,
        mode: GitResetMode,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = workspace_root(repository) else {
            return invalid_action("本地状态管理只适用于具有工作区的 Git 仓库。");
        };
        let resolution = self.resolve_revision(root, target_revision, cancel);
        if !resolution.is_success() {
            let invalid_target = resolution.failure_kind == GitOperationFailureKind::InvalidRequest
                || (resolution.exit_code == Some(1)
                    && resolution.failure_kind == GitOperationFailureKind::CommandFailed);
            if !invalid_target {
                return self.mutation_failure(repository, &resolution);
            }
            return invalid_action("Reset 目标不存在或不是唯一提交。");
        }
        let resolved = resolution.standard_output.trim().to_owned();
        let option = match mode {
            GitResetMode::Soft => "--soft",
            GitResetMode::Mixed => "--mixed",
            GitResetMode::Hard => "--hard",
        };
        self.run_mutation(
            repository,
            &["reset".to_owned(), option.to_owned(), resolved],
            cancel,
        )
    }

    pub fn rollback<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        changed_file: &GitChangedFile,
        cancel: &C,
    ) -> GitActionResult {
        self.rollback_many(repository, std::slice::from_ref(changed_file), true, cancel)
    }

    pub fn rollback_many<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        changed_files: &[GitChangedFile],
        delete_locally_added_files: bool,
        cancel: &C,
    ) -> GitActionResult {
        if changed_files.is_empty() {
            return invalid_action("没有选择要回滚的文件。");
        }
        let Some(root) = workspace_root(repository) else {
            return invalid_action("本地状态管理只适用于具有工作区的 Git 仓库。");
        };
        let mut targets: Vec<RollbackTarget> = Vec::new();
        for changed_file in changed_files {
            if changed_file.kind == GitChangeKind::Unmerged {
                return invalid_action("冲突文件必须在阶段四的冲突流程中处理，不能直接 Rollback。");
            }
            let Some((relative_path, full_path)) =
                normalize_relative_path(root, &changed_file.relative_path)
            else {
                return invalid_action("Rollback 文件路径越过了仓库边界。");
            };
            let mut original_relative_path = None;
            let mut original_full_path = None;
            if let Some(original) = changed_file
                .original_relative_path
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                let Some((normalized, full)) = normalize_relative_path(root, original) else {
                    return invalid_action("Rollback 原文件路径越过了仓库边界。");
                };
                original_relative_path = Some(normalized);
                original_full_path = Some(full);
            }
            targets.push(RollbackTarget {
                file: changed_file.clone(),
                relative_path,
                full_path,
                original_relative_path,
                original_full_path,
            });
        }
        for target in &targets {
            let result =
                self.rollback_target(root, repository, target, delete_locally_added_files, cancel);
            if !result.is_success {
                return result;
            }
        }
        self.read_actual_status(repository)
    }

    fn rollback_target<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        repository: &GitRepositorySnapshot,
        target: &RollbackTarget,
        delete_locally_added_files: bool,
        cancel: &C,
    ) -> GitActionResult {
        let changed_file = &target.file;
        let relative_path = &target.relative_path;
        let full_path = &target.full_path;
        let has_untracked_worktree_file = changed_file.work_tree_status == '?';

        if changed_file.group == GitChangeGroup::UnversionedFiles {
            if !delete_locally_added_files {
                return GitActionResult::success(None);
            }
            let recycle = (self.move_to_recycle_bin)(full_path);
            if !recycle.is_success {
                return self.failure_with_actual_status(
                    repository,
                    recycle.error_message.unwrap_or_default(),
                );
            }
            return GitActionResult::success(None);
        }
        if matches!(
            changed_file.kind,
            GitChangeKind::Added | GitChangeKind::Copied
        ) {
            if changed_file.has_staged_changes {
                let unstage = self.run_with(
                    &self.runner,
                    root,
                    &["restore", "--staged", "--", relative_path],
                    GitCommandMode::LocalWrite,
                    cancel,
                );
                if !unstage.is_success() {
                    return self.mutation_failure(repository, &unstage);
                }
            }
            if !delete_locally_added_files {
                return GitActionResult::success(None);
            }
            let recycle = (self.move_to_recycle_bin)(full_path);
            return if recycle.is_success {
                GitActionResult::success(None)
            } else {
                self.failure_with_actual_status(
                    repository,
                    recycle.error_message.unwrap_or_default(),
                )
            };
        }
        if has_untracked_worktree_file {
            let recycle = (self.move_to_recycle_bin)(full_path);
            if !recycle.is_success {
                return self.failure_with_actual_status(
                    repository,
                    recycle.error_message.unwrap_or_default(),
                );
            }
        }
        if changed_file.kind == GitChangeKind::Renamed && target.original_relative_path.is_some() {
            let original = target
                .original_relative_path
                .as_deref()
                .expect("已判断原路径存在");
            let unstage = self.run_with(
                &self.runner,
                root,
                &["restore", "--staged", "--", original, relative_path],
                GitCommandMode::LocalWrite,
                cancel,
            );
            if !unstage.is_success() {
                return self.mutation_failure(repository, &unstage);
            }
            if Path::new(full_path).exists() {
                let recycle = (self.move_to_recycle_bin)(full_path);
                if !recycle.is_success {
                    return self.failure_with_actual_status(
                        repository,
                        recycle.error_message.unwrap_or_default(),
                    );
                }
            }
            let restore_original = self.run_with(
                &self.runner,
                root,
                &["restore", "--source=HEAD", "--worktree", "--", original],
                GitCommandMode::LocalWrite,
                cancel,
            );
            return if restore_original.is_success() {
                GitActionResult::success(None)
            } else {
                self.mutation_failure(repository, &restore_original)
            };
        }
        let restore = self.run_with(
            &self.runner,
            root,
            &[
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
                relative_path,
            ],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if restore.is_success() {
            GitActionResult::success(None)
        } else {
            self.mutation_failure(repository, &restore)
        }
    }

    fn run_mutation<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        arguments: &[String],
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = workspace_root(repository) else {
            return invalid_action("本地状态管理只适用于具有工作区的 Git 仓库。");
        };
        let result = self.run_with(
            &self.runner,
            root,
            arguments,
            GitCommandMode::LocalWrite,
            cancel,
        );
        if result.is_success() {
            self.read_actual_status(repository)
        } else {
            self.mutation_failure(repository, &result)
        }
    }

    fn read_actual_status(&self, repository: &GitRepositorySnapshot) -> GitActionResult {
        let status = self.status_service.read(repository, &NoCancellation);
        GitActionResult::success(if status.is_success {
            status.snapshot
        } else {
            None
        })
    }

    fn failure_with_actual_status(
        &self,
        repository: &GitRepositorySnapshot,
        error_message: impl Into<String>,
    ) -> GitActionResult {
        let status = self.status_service.read(repository, &NoCancellation);
        GitActionResult::failure(
            GitOperationFailureKind::CommandFailed,
            error_message,
            if status.is_success {
                status.snapshot
            } else {
                None
            },
        )
    }

    fn mutation_failure(
        &self,
        repository: &GitRepositorySnapshot,
        result: &GitCommandResult,
    ) -> GitActionResult {
        let status = self.status_service.read(repository, &NoCancellation);
        GitActionResult::failure(
            result.failure_kind.normalized(),
            result.error_message.clone(),
            if status.is_success {
                status.snapshot
            } else {
                None
            },
        )
    }

    fn resolve_revision<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        revision: &str,
        cancel: &C,
    ) -> GitCommandResult {
        if revision.trim().is_empty()
            || revision.starts_with('-')
            || revision.contains(['\0', '\r', '\n'])
        {
            return GitCommandResult::synthetic_failure(
                None,
                "Reset 目标无效。",
                GitOperationFailureKind::InvalidRequest,
            );
        }
        let value = format!("{revision}^{{commit}}");
        self.run_with(
            &self.runner,
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &value,
            ],
            GitCommandMode::LocalQuery,
            cancel,
        )
    }

    fn run_with<C: GitCancellation + ?Sized>(
        &self,
        runner: &GitCommandRunner,
        root: &str,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        mode: GitCommandMode,
        cancel: &C,
    ) -> GitCommandResult {
        runner.run(
            self.runtime.executable().expect("构造时已校验"),
            root,
            arguments,
            mode,
            cancel,
        )
    }
}

struct RollbackTarget {
    file: GitChangedFile,
    relative_path: String,
    full_path: String,
    original_relative_path: Option<String>,
    #[allow(dead_code)]
    original_full_path: Option<String>,
}

fn workspace_root(repository: &GitRepositorySnapshot) -> Option<&str> {
    if repository.kind == GitRepositoryKind::WorkingTree {
        repository
            .repository_root
            .as_deref()
            .filter(|root| !root.trim().is_empty())
    } else {
        None
    }
}

fn invalid_action(message: impl Into<String>) -> GitActionResult {
    GitActionResult::failure(GitOperationFailureKind::InvalidRequest, message, None)
}

/// 只接受 `stash@{非负整数}`，防止把任意修订名作为 stash 操作参数。
pub fn is_stash_reference(value: &str) -> bool {
    let Some(inner) = value
        .strip_prefix("stash@{")
        .and_then(|rest| rest.strip_suffix('}'))
    else {
        return false;
    };
    !inner.is_empty() && inner.bytes().all(|byte| byte.is_ascii_digit())
}

/// 解析 `stash list --format=%gd\x1f%H\x1f%P\x1f%aI\x1f%s` 输出。
pub fn parse_stashes(output: &str) -> Option<Vec<GitStashInfo>> {
    let mut parsed = Vec::new();
    for raw_line in output.split('\n').filter(|line| !line.is_empty()) {
        let line = raw_line.trim_end_matches('\r');
        let fields: Vec<&str> = line.split(FIELD_SEPARATOR).collect();
        if fields.len() != 5 || DateTime::parse_from_rfc3339(fields[3]).is_err() {
            return None;
        }
        let parent = fields[2].split_whitespace().next().unwrap_or("").to_owned();
        let (branch, message) = parse_stash_subject(fields[4]);
        parsed.push(GitStashInfo {
            reference: fields[0].to_owned(),
            commit_hash: fields[1].to_owned(),
            parent_hash: parent,
            date: fields[3].to_owned(),
            subject: fields[4].to_owned(),
            branch,
            message,
        });
    }
    Some(parsed)
}

/// 从 `On <branch>: <message>` / `WIP on <branch>: <message>` 主题提取分支与消息。
pub fn parse_stash_subject(subject: &str) -> (String, String) {
    let lower = subject.to_lowercase();
    let prefix_length = if lower.starts_with("on ") {
        "On ".len()
    } else if lower.starts_with("wip on ") {
        "WIP on ".len()
    } else {
        0
    };
    if prefix_length == 0 || subject.len() < prefix_length {
        return (String::new(), subject.to_owned());
    }
    let Some(relative_separator) = subject[prefix_length..].find(": ") else {
        return (String::new(), subject.to_owned());
    };
    let separator = prefix_length + relative_separator;
    if separator <= prefix_length {
        return (String::new(), subject.to_owned());
    }
    let branch = subject[prefix_length..separator].trim().to_owned();
    let message = subject[separator + 2..].trim().to_owned();
    if message.is_empty() {
        (branch, subject.to_owned())
    } else {
        (branch, message)
    }
}
