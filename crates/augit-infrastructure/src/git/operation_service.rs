//! Merge/Rebase/Cherry-Pick/Revert 会话与 Smart Checkout。
//!
//! 状态完全来自 `.git` 标记、未合并索引和暂存差异；Smart Checkout 使用带唯一标记的临时 stash，
//! 恢复冲突时保留 stash 并进入统一 Continue 流程。

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use augit_core::git::{
    GitAdvancedOperationKind, GitAdvancedOperationResult, GitOperationAction,
    GitOperationFailureKind, GitOperationKind, GitOperationRequest, GitOperationSession,
    GitRepositoryKind, GitRepositorySnapshot, GitRuntimeInfo,
};
use sha2::{Digest, Sha256};

use super::cancel::{GitCancellation, NoCancellation};
use super::command_result::{GitCommandMode, GitCommandResult};
use super::command_runner::GitCommandRunner;
use super::conflict_index::{parse_conflict_index, GitConflictIndexEntry};
use super::repository_service::detect_operation;
use super::status_service::GitStatusService;

const SMART_CHECKOUT_MARKER: &str = "Augit Smart Checkout ";

#[derive(Debug)]
pub struct GitOperationService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
    status_service: GitStatusService,
    smart_checkout: Mutex<Option<String>>,
}

impl GitOperationService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        let runner =
            GitCommandRunner::with_limits(std::time::Duration::from_secs(30), 16 * 1024 * 1024);
        Self::with_runner(runtime, runner)
    }

    pub fn with_runner(runtime: GitRuntimeInfo, runner: GitCommandRunner) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        let status_service = GitStatusService::with_runner(runtime.clone(), runner.clone())?;
        Ok(Self {
            runtime,
            runner,
            status_service,
            smart_checkout: Mutex::new(None),
        })
    }

    pub fn inspect<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitAdvancedOperationResult {
        if operation_root(repository).is_none() {
            return invalid("高级 Git 操作只适用于具有工作区的 Git 仓库。");
        }
        self.read_actual_state(repository, cancel)
    }

    pub fn start<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        request: &GitOperationRequest,
        cancel: &C,
    ) -> GitAdvancedOperationResult {
        let Some(root) = operation_root(repository) else {
            return invalid("高级 Git 操作只适用于具有工作区的 Git 仓库。");
        };
        let before = self.read_actual_state(repository, cancel);
        let Some(before_session) = before.session.clone() else {
            return before;
        };
        if !before.is_success {
            return before;
        }
        if before_session.is_in_progress || before_session.has_conflicts {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "当前仓库已有进行中的 Git 操作或未解决冲突。",
                Some(before_session),
                before.actual_status,
            );
        }
        let revision = request.revision.trim();
        if !is_safe_token(revision) {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "目标提交、分支或标签无效。",
                Some(before_session),
                before.actual_status,
            );
        }
        let value = format!("{revision}^{{commit}}");
        let revision_result = self.run(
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
        if !revision_result.is_success() {
            return GitAdvancedOperationResult::failure(
                revision_result.failure_kind.normalized(),
                "指定提交、分支或标签不存在。",
                Some(before_session),
                before.actual_status,
            );
        }
        let arguments: Vec<&str> = match request.kind {
            GitAdvancedOperationKind::Merge => vec!["merge", "--no-edit", "--", revision],
            GitAdvancedOperationKind::Rebase => vec!["rebase", "--", revision],
            GitAdvancedOperationKind::CherryPick => vec!["cherry-pick", "--", revision],
            GitAdvancedOperationKind::Revert => vec!["revert", "--no-edit", "--", revision],
        };
        let command = self.run(root, &arguments, GitCommandMode::LocalWrite, cancel);
        self.finish_command(repository, &command)
    }

    pub fn execute_action<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        action: GitOperationAction,
        cancel: &C,
    ) -> GitAdvancedOperationResult {
        let Some(root) = operation_root(repository) else {
            return invalid("高级 Git 操作只适用于具有工作区的 Git 仓库。");
        };
        let before = self.read_actual_state(repository, cancel);
        let Some(before_session) = before.session.clone() else {
            return before;
        };
        if !before.is_success {
            return before;
        }
        if !before_session.supports(action) {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "当前 Git 操作不支持所选动作，仓库未被修改。",
                Some(before_session),
                before.actual_status,
            );
        }
        if before_session.kind == GitOperationKind::SmartCheckout {
            return self.complete_smart_checkout(repository, before, cancel);
        }
        let Some(arguments) = create_action_arguments(before_session.kind, action) else {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "当前 Git 操作不支持所选动作，仓库未被修改。",
                Some(before_session),
                before.actual_status,
            );
        };
        let command = self.run(root, &arguments, GitCommandMode::LocalWrite, cancel);
        self.finish_command(repository, &command)
    }

    pub fn smart_checkout<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        branch_name: &str,
        cancel: &C,
    ) -> GitAdvancedOperationResult {
        let Some(root) = operation_root(repository) else {
            return invalid("高级 Git 操作只适用于具有工作区的 Git 仓库。");
        };
        let target_branch = branch_name.trim();
        if !is_safe_token(target_branch) {
            return invalid("目标本地分支名称无效。");
        }
        let before = self.read_actual_state(repository, cancel);
        let Some(before_session) = before.session.clone() else {
            return before;
        };
        if !before.is_success {
            return before;
        }
        if before_session.is_in_progress || before_session.has_conflicts {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "当前仓库已有进行中的 Git 操作或未解决冲突。",
                Some(before_session),
                before.actual_status,
            );
        }
        let status_snapshot = before.actual_status.clone().expect("成功会话必带实际状态");
        if status_snapshot
            .current_branch
            .as_deref()
            .is_none_or(|branch| branch.trim().is_empty())
        {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Smart Checkout 需要从本地分支开始，当前处于分离 HEAD 或无提交状态。",
                Some(before_session),
                before.actual_status,
            );
        }
        let ref_name = format!("refs/heads/{target_branch}");
        let branch = self.run(
            root,
            &["show-ref", "--verify", "--quiet", &ref_name],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !branch.is_success() {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "目标本地分支不存在。",
                Some(before_session),
                before.actual_status,
            );
        }
        if status_snapshot.files.is_empty() {
            let direct_switch = self.run(
                root,
                &["switch", target_branch],
                GitCommandMode::LocalWrite,
                cancel,
            );
            let direct_actual = self.read_actual_state(repository, &NoCancellation);
            return if direct_switch.is_success() {
                direct_actual
            } else {
                GitAdvancedOperationResult::failure(
                    direct_switch.failure_kind.normalized(),
                    direct_switch.error_message,
                    direct_actual.session,
                    direct_actual.actual_status,
                )
            };
        }
        let message = format!("{SMART_CHECKOUT_MARKER}{}", new_marker_token());
        let stash = self.run(
            root,
            &[
                "stash",
                "push",
                "--include-untracked",
                "--message",
                &message,
            ],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if !stash.is_success() {
            let actual = self.read_actual_state(repository, &NoCancellation);
            return GitAdvancedOperationResult::failure(
                stash.failure_kind.normalized(),
                stash.error_message,
                actual.session,
                actual.actual_status,
            );
        }
        let Some(stash_hash) = self.resolve_revision(root, "refs/stash", &NoCancellation) else {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::CommandFailed,
                "Git 已执行临时 stash，但无法确认对应提交，Smart Checkout 已停止。",
                Some(before_session),
                before.actual_status,
            );
        };
        let switched = self.run(
            root,
            &["switch", target_branch],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if !switched.is_success() {
            let restored = self.run(
                root,
                &["stash", "apply", "--index", &stash_hash],
                GitCommandMode::LocalWrite,
                &NoCancellation,
            );
            if restored.is_success() {
                let _ = self.drop_stash(root, &stash_hash, &NoCancellation);
            } else {
                self.set_smart_checkout(Some(stash_hash));
            }
            let actual = self.read_actual_state(repository, &NoCancellation);
            return GitAdvancedOperationResult::failure(
                switched.failure_kind.normalized(),
                switched.error_message,
                actual.session,
                actual.actual_status,
            );
        }
        let applied = self.run(
            root,
            &["stash", "apply", "--index", &stash_hash],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if !applied.is_success() {
            self.set_smart_checkout(Some(stash_hash));
            let conflicted = self.read_actual_state(repository, &NoCancellation);
            return GitAdvancedOperationResult::failure(
                applied.failure_kind.normalized(),
                applied.error_message,
                conflicted.session,
                conflicted.actual_status,
            );
        }
        let dropped = self.drop_stash(root, &stash_hash, &NoCancellation);
        let completed = self.read_actual_state(repository, &NoCancellation);
        if dropped.is_success() {
            completed
        } else {
            GitAdvancedOperationResult::failure(
                dropped.failure_kind.normalized(),
                "分支切换和改动恢复已经完成，但临时 stash 未能删除，请在 Stash 管理中确认后手工处理。",
                completed.session,
                completed.actual_status,
            )
        }
    }

    fn complete_smart_checkout<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        before: GitAdvancedOperationResult,
        cancel: &C,
    ) -> GitAdvancedOperationResult {
        let Some(stash_hash) = self
            .smart_checkout
            .lock()
            .ok()
            .and_then(|value| value.clone())
        else {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Smart Checkout 会话已经失效，临时 stash 已保留以避免数据丢失。",
                before.session,
                before.actual_status,
            );
        };
        let Some(root) = repository.repository_root.as_deref() else {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Smart Checkout 会话已经失效，临时 stash 已保留以避免数据丢失。",
                before.session,
                before.actual_status,
            );
        };
        let dropped = self.drop_stash(root, &stash_hash, cancel);
        if dropped.is_success() {
            self.set_smart_checkout(None);
        }
        let actual = self.read_actual_state(repository, &NoCancellation);
        if dropped.is_success() {
            actual
        } else {
            GitAdvancedOperationResult::failure(
                dropped.failure_kind.normalized(),
                "冲突已解决，但临时 stash 未能删除，请在 Stash 管理中确认后手工处理。",
                actual.session,
                actual.actual_status,
            )
        }
    }

    fn finish_command(
        &self,
        repository: &GitRepositorySnapshot,
        command: &GitCommandResult,
    ) -> GitAdvancedOperationResult {
        let actual = self.read_actual_state(repository, &NoCancellation);
        if !command.is_success() {
            return GitAdvancedOperationResult::failure(
                command.failure_kind.normalized(),
                command.error_message.clone(),
                actual.session,
                actual.actual_status,
            );
        }
        if actual.is_success {
            actual
        } else {
            GitAdvancedOperationResult::failure(
                actual.failure_kind,
                actual
                    .error_message
                    .unwrap_or_else(|| "Git 操作完成后无法读取仓库实际状态。".to_owned()),
                actual.session,
                actual.actual_status,
            )
        }
    }

    fn read_actual_state<C: GitCancellation + ?Sized>(
        &self,
        original: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitAdvancedOperationResult {
        let (Some(root), Some(git_directory)) = (
            original.repository_root.as_deref(),
            original.git_directory.as_deref(),
        ) else {
            return invalid("仓库工作区或 Git 元数据目录已经不存在。");
        };
        if !Path::new(root).is_dir() || !Path::new(git_directory).is_dir() {
            return invalid("仓库工作区或 Git 元数据目录已经不存在。");
        }
        let conflict_result = self.run(
            root,
            &["ls-files", "--unmerged", "-z"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !conflict_result.is_success() || conflict_result.is_output_truncated {
            let message = if conflict_result.is_output_truncated {
                "冲突文件列表超过 16 MB，已停止读取。".to_owned()
            } else if conflict_result.error_message.is_empty() {
                "无法解析冲突文件列表。".to_owned()
            } else {
                conflict_result.error_message.clone()
            };
            return GitAdvancedOperationResult::failure(
                conflict_result.failure_kind.normalized(),
                message,
                None,
                None,
            );
        }
        let Some(conflicts) = parse_conflict_index(&conflict_result.standard_output) else {
            return GitAdvancedOperationResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析冲突文件列表。",
                None,
                None,
            );
        };
        let status = self.status_service.read(original, cancel);
        if !status.is_success {
            return GitAdvancedOperationResult::failure(
                status.failure_kind,
                status.error_message.unwrap_or_default(),
                None,
                None,
            );
        }
        let snapshot = status.snapshot.expect("成功状态必带快照");
        let mut kind = detect_operation(git_directory);
        let existing_smart = self
            .smart_checkout
            .lock()
            .ok()
            .and_then(|value| value.clone());
        let mut smart = existing_smart;
        if smart.is_none() && kind == GitOperationKind::None {
            smart = self.find_smart_checkout_context(root, cancel);
            if let Some(hash) = smart.clone() {
                self.set_smart_checkout(Some(hash));
            }
        }
        if smart.is_some() && kind == GitOperationKind::None {
            kind = GitOperationKind::SmartCheckout;
        }
        let has_conflicts = !conflicts.is_empty();
        let in_progress = kind != GitOperationKind::None;
        let mut has_required_staged_changes = true;
        if !has_conflicts
            && matches!(
                kind,
                GitOperationKind::CherryPick | GitOperationKind::Revert
            )
        {
            let staged = self.runner.run_with_additional_success_exit_codes(
                self.runtime.executable().expect("构造时已校验"),
                root,
                &["diff", "--cached", "--quiet", "--ignore-submodules", "--"],
                GitCommandMode::LocalQuery,
                &[1],
                cancel,
            );
            if !staged.is_success() {
                let message = if staged.error_message.is_empty() {
                    "无法确认当前 Git 操作是否仍有可提交内容。".to_owned()
                } else {
                    staged.error_message
                };
                return GitAdvancedOperationResult::failure(
                    staged.failure_kind.normalized(),
                    message,
                    None,
                    None,
                );
            }
            has_required_staged_changes = staged.exit_code == Some(1);
        }
        let supports_continue = matches!(
            kind,
            GitOperationKind::Merge
                | GitOperationKind::Rebase
                | GitOperationKind::CherryPick
                | GitOperationKind::Revert
                | GitOperationKind::SmartCheckout
        );
        let can_continue =
            in_progress && !has_conflicts && supports_continue && has_required_staged_changes;
        let can_skip = matches!(
            kind,
            GitOperationKind::Rebase | GitOperationKind::CherryPick | GitOperationKind::Revert
        );
        let can_abort = matches!(
            kind,
            GitOperationKind::Merge
                | GitOperationKind::Rebase
                | GitOperationKind::CherryPick
                | GitOperationKind::Revert
        );
        let (current_step, total_steps) = read_operation_progress(git_directory, kind);
        let session = GitOperationSession {
            kind,
            is_in_progress: in_progress,
            has_conflicts,
            current_branch: snapshot.current_branch.clone(),
            conflict_files: conflicts
                .iter()
                .map(GitConflictIndexEntry::to_info)
                .collect(),
            can_continue,
            can_skip,
            can_abort,
            current_step,
            total_steps,
            supports_continue,
        };
        GitAdvancedOperationResult::success(session, Some(snapshot))
    }

    fn drop_stash<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        stash_hash: &str,
        cancel: &C,
    ) -> GitCommandResult {
        let list = self.run(
            root,
            &["stash", "list", "--format=%gd%x00%H", "-z"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !list.is_success() {
            return list;
        }
        let fields: Vec<&str> = list
            .standard_output
            .split('\0')
            .filter(|field| !field.is_empty())
            .collect();
        let mut index = 0usize;
        while index + 1 < fields.len() {
            if fields[index + 1].eq_ignore_ascii_case(stash_hash) {
                return self.run(
                    root,
                    &["stash", "drop", fields[index]],
                    GitCommandMode::LocalWrite,
                    cancel,
                );
            }
            index += 2;
        }
        GitCommandResult::synthetic_failure(
            Some(1),
            "找不到 Smart Checkout 创建的临时 stash。",
            GitOperationFailureKind::CommandFailed,
        )
    }

    fn find_smart_checkout_context<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        cancel: &C,
    ) -> Option<String> {
        let list = self.run(
            root,
            &["stash", "list", "--format=%H%x00%gs", "-z"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !list.is_success() {
            return None;
        }
        let fields: Vec<&str> = list
            .standard_output
            .split('\0')
            .filter(|field| !field.is_empty())
            .collect();
        let mut index = 0usize;
        while index + 1 < fields.len() {
            if fields[index + 1].contains(SMART_CHECKOUT_MARKER) {
                return Some(fields[index].to_owned());
            }
            index += 2;
        }
        None
    }

    fn resolve_revision<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        revision: &str,
        cancel: &C,
    ) -> Option<String> {
        let result = self.run(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                revision,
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

    fn set_smart_checkout(&self, value: Option<String>) {
        if let Ok(mut slot) = self.smart_checkout.lock() {
            *slot = value;
        }
    }

    fn run<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        mode: GitCommandMode,
        cancel: &C,
    ) -> GitCommandResult {
        self.runner.run(
            self.runtime.executable().expect("构造时已校验"),
            root,
            arguments,
            mode,
            cancel,
        )
    }
}

fn operation_root(repository: &GitRepositorySnapshot) -> Option<&str> {
    if repository.kind == GitRepositoryKind::WorkingTree {
        repository
            .repository_root
            .as_deref()
            .filter(|root| !root.trim().is_empty())
    } else {
        None
    }
}

fn invalid(message: impl Into<String>) -> GitAdvancedOperationResult {
    GitAdvancedOperationResult::failure(
        GitOperationFailureKind::InvalidRequest,
        message,
        None,
        None,
    )
}

fn is_safe_token(value: &str) -> bool {
    !value.trim().is_empty() && !value.starts_with('-') && !value.contains(['\0', '\r', '\n'])
}

fn create_action_arguments(
    kind: GitOperationKind,
    action: GitOperationAction,
) -> Option<Vec<String>> {
    let operation = match kind {
        GitOperationKind::Merge => "merge",
        GitOperationKind::Rebase => "rebase",
        GitOperationKind::CherryPick => "cherry-pick",
        GitOperationKind::Revert => "revert",
        _ => return None,
    };
    let arguments: Vec<String> = match action {
        GitOperationAction::Continue => {
            if kind == GitOperationKind::Rebase {
                vec![
                    "-c".to_owned(),
                    "core.editor=true".to_owned(),
                    "-c".to_owned(),
                    "sequence.editor=true".to_owned(),
                    operation.to_owned(),
                    "--continue".to_owned(),
                ]
            } else {
                vec![
                    "-c".to_owned(),
                    "core.editor=true".to_owned(),
                    operation.to_owned(),
                    "--continue".to_owned(),
                ]
            }
        }
        GitOperationAction::Skip => vec![operation.to_owned(), "--skip".to_owned()],
        GitOperationAction::Abort => vec![operation.to_owned(), "--abort".to_owned()],
    };
    Some(arguments)
}

fn read_operation_progress(
    git_directory: &str,
    kind: GitOperationKind,
) -> (Option<i32>, Option<i32>) {
    if kind != GitOperationKind::Rebase {
        return (None, None);
    }
    let merge_directory = Path::new(git_directory).join("rebase-merge");
    if merge_directory.is_dir() {
        return read_progress_pair(
            &merge_directory.join("msgnum"),
            &merge_directory.join("end"),
        );
    }
    let apply_directory = Path::new(git_directory).join("rebase-apply");
    if apply_directory.is_dir() {
        return read_progress_pair(&apply_directory.join("next"), &apply_directory.join("last"));
    }
    (None, None)
}

fn read_progress_pair(current_path: &Path, total_path: &Path) -> (Option<i32>, Option<i32>) {
    let current = read_positive_number(current_path);
    let total = read_positive_number(total_path);
    match (current, total) {
        (Some(current), Some(total)) if current > 0 && total > 0 && current <= total => {
            (Some(current), Some(total))
        }
        _ => (None, None),
    }
}

fn read_positive_number(path: &Path) -> Option<i32> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 32 {
        return None;
    }
    let mut contents = String::new();
    fs::File::open(path)
        .ok()?
        .read_to_string(&mut contents)
        .ok()?;
    contents
        .trim()
        .parse::<i32>()
        .ok()
        .filter(|value| *value > 0)
}

fn new_marker_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(
        &STASH_COUNTER
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .to_le_bytes(),
    );
    hex::encode(&hasher.finalize()[..16])
}

static STASH_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
