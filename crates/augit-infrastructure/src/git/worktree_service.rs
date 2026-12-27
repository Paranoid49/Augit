//! Worktree 列表、创建、安全移除与移除就绪检查。

use std::path::Path;

use augit_core::git::{
    GitActionResult, GitOperationFailureKind, GitRepositorySnapshot, GitRuntimeInfo,
    GitWorktreeInfo, GitWorktreeListResult, GitWorktreeRemovalReadiness,
    GitWorktreeRemovalReadinessResult,
};

use super::cancel::{GitCancellation, NoCancellation};
use super::command_result::GitCommandMode;
use super::command_runner::GitCommandRunner;
use super::paths::{normalize_full_path, paths_equal};
use super::status_service::GitStatusService;
use super::terminal_sessions::GitTerminalSessions;

#[derive(Debug, Clone)]
pub struct GitWorktreeService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
    status_service: GitStatusService,
    terminal_sessions: GitTerminalSessions,
}

impl GitWorktreeService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        let runner =
            GitCommandRunner::with_limits(std::time::Duration::from_secs(30), 8 * 1024 * 1024);
        let status_service = GitStatusService::new(runtime.clone())?;
        Self::with_components(
            runtime,
            runner,
            status_service,
            GitTerminalSessions::default(),
        )
    }

    pub fn with_components(
        runtime: GitRuntimeInfo,
        runner: GitCommandRunner,
        status_service: GitStatusService,
        terminal_sessions: GitTerminalSessions,
    ) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self {
            runtime,
            runner,
            status_service,
            terminal_sessions,
        })
    }

    pub fn read<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitWorktreeListResult {
        let Some(root) = worktree_root(repository) else {
            return GitWorktreeListResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Worktree 管理只适用于具有工作区的 Git 仓库。",
            );
        };
        let result = self.run(
            root,
            &["worktree", "list", "--porcelain", "-z"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return GitWorktreeListResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        if result.is_output_truncated {
            return GitWorktreeListResult::failure(
                GitOperationFailureKind::CommandFailed,
                "Worktree 列表超过 8 MB，已停止读取。",
            );
        }
        let Some(worktrees) = parse_worktrees(&result.standard_output, root) else {
            return GitWorktreeListResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析 Worktree 列表。",
            );
        };
        GitWorktreeListResult::success(worktrees)
    }

    pub fn create<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        destination_path: &str,
        source_branch: &str,
        new_branch: Option<&str>,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = worktree_root(repository) else {
            return invalid_action("Worktree 管理只适用于具有工作区的 Git 仓库。");
        };
        let Some(destination) = normalize_full_path(destination_path) else {
            let message = if destination_path.trim().is_empty() {
                "Worktree 路径不能为空。"
            } else {
                "Worktree 路径无效。"
            };
            return invalid_action(message);
        };
        if resolve_revision(self, root, source_branch, cancel).is_none() {
            return invalid_action("Worktree 来源分支不存在或不是唯一提交。");
        }
        if let Some(new_branch) = new_branch.filter(|value| !value.trim().is_empty()) {
            let name_result = self.run(
                root,
                &["check-ref-format", "--branch", new_branch],
                GitCommandMode::LocalQuery,
                cancel,
            );
            if !name_result.is_success() || new_branch.starts_with('-') {
                return invalid_action("新 Worktree 分支名称不符合 Git 规则。");
            }
        }
        let mut arguments: Vec<String> = vec!["worktree".to_owned(), "add".to_owned()];
        if let Some(new_branch) = new_branch.filter(|value| !value.trim().is_empty()) {
            arguments.push("-b".to_owned());
            arguments.push(new_branch.to_owned());
        }
        arguments.push(destination);
        arguments.push(source_branch.to_owned());
        let result = self.run(root, &arguments, GitCommandMode::LocalWrite, cancel);
        if result.is_success() {
            self.read_actual_status(repository)
        } else {
            self.mutation_failure(repository, &result)
        }
    }

    pub fn inspect_removal_readiness<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        worktree_path: &str,
        cancel: &C,
    ) -> GitWorktreeRemovalReadinessResult {
        if worktree_root(repository).is_none() {
            return GitWorktreeRemovalReadinessResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Worktree 管理只适用于具有工作区的 Git 仓库。",
            );
        }
        let Some(resolved_path) = normalize_full_path(worktree_path) else {
            let message = if worktree_path.trim().is_empty() {
                "Worktree 路径不能为空。"
            } else {
                "Worktree 路径无效。"
            };
            return GitWorktreeRemovalReadinessResult::failure(
                GitOperationFailureKind::InvalidRequest,
                message,
            );
        };
        let list = self.read(repository, cancel);
        if !list.is_success {
            return GitWorktreeRemovalReadinessResult::failure(
                list.failure_kind,
                list.error_message.unwrap_or_default(),
            );
        }
        let worktrees = list.worktrees.expect("成功读取必带 Worktree 列表");
        let Some(target) = worktrees
            .iter()
            .find(|worktree| paths_equal(&worktree.path, &resolved_path))
        else {
            return GitWorktreeRemovalReadinessResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "指定路径不是当前仓库登记的 Worktree。",
            );
        };
        if target.is_current {
            return readiness(false, true, false, Some("当前窗口正在使用此 Worktree。"));
        }
        if target.is_main {
            return readiness(false, true, false, Some("仓库的主工作树不能移除。"));
        }
        if target.is_locked {
            return readiness(
                false,
                true,
                false,
                Some(&format!(
                    "Worktree 已锁定：{}",
                    target.lock_reason.as_deref().unwrap_or("未说明原因")
                )),
            );
        }
        if !Path::new(&target.path).is_dir() {
            return readiness(false, false, false, Some("Worktree 目录不存在。"));
        }
        let Some(_terminal_lease) = self.terminal_sessions.try_acquire(&target.path) else {
            return readiness(false, true, true, Some("存在运行中的内置终端会话。"));
        };
        let status = self.run(
            &target.path,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=all",
            ],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !status.is_success() {
            return GitWorktreeRemovalReadinessResult::failure(
                status.failure_kind.normalized(),
                status.error_message,
            );
        }
        let clean = !status.is_output_truncated && status.standard_output.is_empty();
        readiness(
            clean,
            clean,
            false,
            if clean {
                None
            } else {
                Some("存在本地改动或未跟踪文件。")
            },
        )
    }

    pub fn remove<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        worktree_path: &str,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = worktree_root(repository) else {
            return invalid_action("Worktree 管理只适用于具有工作区的 Git 仓库。");
        };
        let Some(resolved_path) = normalize_full_path(worktree_path) else {
            let message = if worktree_path.trim().is_empty() {
                "Worktree 路径不能为空。"
            } else {
                "Worktree 路径无效。"
            };
            return invalid_action(message);
        };
        let list = self.read(repository, cancel);
        if !list.is_success {
            return GitActionResult::failure(
                list.failure_kind,
                list.error_message.unwrap_or_default(),
                None,
            );
        }
        let worktrees = list.worktrees.expect("成功读取必带 Worktree 列表");
        let Some(target) = worktrees
            .iter()
            .find(|worktree| paths_equal(&worktree.path, &resolved_path))
        else {
            return invalid_action("指定路径不是当前仓库登记的 Worktree。");
        };
        if target.is_current {
            return invalid_action("不能从当前窗口移除正在使用的 Worktree。");
        }
        if target.is_main {
            return invalid_action("仓库的主工作树不能移除。");
        }
        if !Path::new(&target.path).is_dir() {
            return invalid_action("Worktree 目录不存在，不能执行安全移除。");
        }
        let Some(_removal_guard) = self.terminal_sessions.try_acquire(&target.path) else {
            return invalid_action(
                "Worktree 对应的 Augit 窗口仍有运行中的内置终端会话，关闭终端后才能安全移除。",
            );
        };
        let status = self.run(
            &target.path,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=all",
            ],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !status.is_success() {
            return GitActionResult::failure(
                status.failure_kind.normalized(),
                status.error_message,
                None,
            );
        }
        if status.is_output_truncated || !status.standard_output.is_empty() {
            return invalid_action("Worktree 存在本地改动或未跟踪文件，不能安全移除。");
        }
        let result = self.run(
            root,
            &["worktree", "remove", &target.path],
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

    fn mutation_failure(
        &self,
        repository: &GitRepositorySnapshot,
        result: &super::command_result::GitCommandResult,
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

    fn run<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        mode: GitCommandMode,
        cancel: &C,
    ) -> super::command_result::GitCommandResult {
        self.runner.run(
            self.runtime.executable().expect("构造时已校验"),
            root,
            arguments,
            mode,
            cancel,
        )
    }
}

fn worktree_root(repository: &GitRepositorySnapshot) -> Option<&str> {
    if repository.kind == augit_core::git::GitRepositoryKind::WorkingTree {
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

fn readiness(
    can_remove: bool,
    is_clean: bool,
    has_active_terminal: bool,
    reason: Option<&str>,
) -> GitWorktreeRemovalReadinessResult {
    GitWorktreeRemovalReadinessResult::success(GitWorktreeRemovalReadiness {
        can_remove,
        is_clean,
        has_active_terminal,
        reason: reason.map(ToOwned::to_owned),
    })
}

fn resolve_revision<C: GitCancellation + ?Sized>(
    service: &GitWorktreeService,
    root: &str,
    revision: &str,
    cancel: &C,
) -> Option<String> {
    if revision.trim().is_empty()
        || revision.starts_with('-')
        || revision.contains(['\0', '\r', '\n'])
    {
        return None;
    }
    let value = format!("{revision}^{{commit}}");
    let result = service.run(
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
    );
    if result.is_success() {
        let trimmed = result.standard_output.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    } else {
        None
    }
}

struct WorktreeBuilder {
    path: Option<String>,
    commit_hash: Option<String>,
    branch: Option<String>,
    is_bare: bool,
    is_detached: bool,
    is_locked: bool,
    lock_reason: Option<String>,
    is_prunable: bool,
    prune_reason: Option<String>,
}

impl WorktreeBuilder {
    fn new(path: String) -> Self {
        Self {
            path: Some(path),
            commit_hash: None,
            branch: None,
            is_bare: false,
            is_detached: false,
            is_locked: false,
            lock_reason: None,
            is_prunable: false,
            prune_reason: None,
        }
    }

    fn build(self, current_repository_root: &str, is_main: bool) -> Option<GitWorktreeInfo> {
        let path = self.path.filter(|path| !path.trim().is_empty())?;
        let is_current = paths_equal(&path, current_repository_root);
        Some(GitWorktreeInfo {
            path,
            commit_hash: self.commit_hash,
            branch: self.branch,
            is_bare: self.is_bare,
            is_detached: self.is_detached,
            is_locked: self.is_locked,
            lock_reason: self.lock_reason,
            is_prunable: self.is_prunable,
            prune_reason: self.prune_reason,
            is_current,
            is_main,
        })
    }
}

/// 解析 `git worktree list --porcelain -z` 输出。
pub fn parse_worktrees(
    output: &str,
    current_repository_root: &str,
) -> Option<Vec<GitWorktreeInfo>> {
    let mut parsed = Vec::new();
    let mut builder: Option<WorktreeBuilder> = None;
    for field in output.split('\0') {
        if field.is_empty() {
            if let Some(current) = builder.take() {
                parsed.push(current.build(current_repository_root, parsed.is_empty())?);
            }
            continue;
        }
        let (key, value) = match field.split_once(' ') {
            Some((key, value)) => (key, value),
            None => (field, ""),
        };
        if key == "worktree" {
            if let Some(previous) = builder.take() {
                parsed.push(previous.build(current_repository_root, parsed.is_empty())?);
            }
            builder = Some(WorktreeBuilder::new(value.to_owned()));
            continue;
        }
        let current = builder.as_mut()?;
        match key {
            "HEAD" => current.commit_hash = Some(value.to_owned()),
            "branch" => {
                current.branch = Some(
                    value
                        .strip_prefix("refs/heads/")
                        .unwrap_or(value)
                        .to_owned(),
                );
            }
            "bare" => current.is_bare = true,
            "detached" => current.is_detached = true,
            "locked" => {
                current.is_locked = true;
                current.lock_reason = if value.is_empty() {
                    None
                } else {
                    Some(value.to_owned())
                };
            }
            "prunable" => {
                current.is_prunable = true;
                current.prune_reason = if value.is_empty() {
                    None
                } else {
                    Some(value.to_owned())
                };
            }
            _ => {}
        }
    }
    if let Some(current) = builder.take() {
        parsed.push(current.build(current_repository_root, parsed.is_empty())?);
    }
    Some(parsed)
}
