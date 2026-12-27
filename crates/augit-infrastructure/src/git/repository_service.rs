//! 仓库探测、初始化和克隆。

use std::fs;
use std::path::Path;
use std::time::Duration;

use augit_core::git::{
    GitOperationFailureKind, GitOperationKind, GitRepositoryKind, GitRepositoryOperationResult,
    GitRepositorySnapshot, GitRuntimeInfo,
};

use super::cancel::{GitCancellation, NoCancellation};
use super::command_result::{GitCommandMode, GitCommandResult};
use super::command_runner::GitCommandRunner;
use super::paths::normalize_full_path;

#[derive(Debug, Clone)]
pub struct GitRepositoryService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
}

impl GitRepositoryService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self {
            runtime,
            runner: GitCommandRunner::new(),
        })
    }

    pub fn with_runner(runtime: GitRuntimeInfo, runner: GitCommandRunner) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self { runtime, runner })
    }

    pub fn runtime(&self) -> &GitRuntimeInfo {
        &self.runtime
    }

    pub fn inspect<C: GitCancellation + ?Sized>(
        &self,
        workspace_path: &str,
        cancel: &C,
    ) -> GitRepositoryOperationResult {
        let Some(full_path) = resolve_existing_directory(workspace_path) else {
            let message = validate_workspace_error(workspace_path);
            return GitRepositoryOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                message,
                None,
            );
        };
        let executable = self.runtime.executable().expect("构造时已校验");
        let git_directory_result = self.runner.run(
            executable,
            &full_path,
            &["rev-parse", "--path-format=absolute", "--absolute-git-dir"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !git_directory_result.is_success() {
            if git_directory_result
                .error_message
                .to_lowercase()
                .contains("not a git repository")
            {
                return GitRepositoryOperationResult::success(
                    GitRepositorySnapshot::plain_directory(full_path),
                );
            }
            return to_failure(&git_directory_result, None);
        }
        let git_directory = normalize_output_path(&git_directory_result.standard_output);
        let bare_result = self.runner.run(
            executable,
            &full_path,
            &["rev-parse", "--is-bare-repository"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !bare_result.is_success() {
            return to_failure(&bare_result, None);
        }
        let is_bare = bare_result
            .standard_output
            .trim()
            .eq_ignore_ascii_case("true");
        let common_result = self.runner.run(
            executable,
            &full_path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !common_result.is_success() {
            return to_failure(&common_result, None);
        }
        let common_directory = normalize_output_path(&common_result.standard_output);
        if is_bare {
            let bare_repository = GitRepositorySnapshot {
                kind: GitRepositoryKind::BareRepository,
                workspace_path: full_path,
                repository_root: None,
                git_directory: Some(git_directory.clone()),
                git_common_directory: Some(common_directory),
                operation: detect_operation(&git_directory),
                has_conflicts: false,
            };
            return GitRepositoryOperationResult::success(bare_repository);
        }
        let root_result = self.runner.run(
            executable,
            &full_path,
            &["rev-parse", "--path-format=absolute", "--show-toplevel"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !root_result.is_success() {
            return to_failure(&root_result, None);
        }
        let conflicts_result = self.runner.run(
            executable,
            &full_path,
            &["ls-files", "--unmerged", "-z"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !conflicts_result.is_success() {
            return to_failure(&conflicts_result, None);
        }
        let repository_root = normalize_output_path(&root_result.standard_output);
        let working_tree = GitRepositorySnapshot {
            kind: GitRepositoryKind::WorkingTree,
            workspace_path: full_path,
            repository_root: Some(repository_root),
            git_directory: Some(git_directory.clone()),
            git_common_directory: Some(common_directory),
            operation: detect_operation(&git_directory),
            has_conflicts: !conflicts_result.standard_output.is_empty(),
        };
        GitRepositoryOperationResult::success(working_tree)
    }

    pub fn initialize<C: GitCancellation + ?Sized>(
        &self,
        workspace_path: &str,
        cancel: &C,
    ) -> GitRepositoryOperationResult {
        let before = self.inspect(workspace_path, cancel);
        if !before.is_success {
            return before;
        }
        let before_repository = before.repository.expect("成功探测必带快照");
        if before_repository.is_repository() {
            return GitRepositoryOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "当前目录已经属于 Git 仓库。",
                Some(before_repository),
            );
        }
        let executable = self.runtime.executable().expect("构造时已校验");
        let result = self.runner.run_with_timeout(
            executable,
            &before_repository.workspace_path,
            &["init"],
            GitCommandMode::LocalWrite,
            Duration::from_secs(30),
            cancel,
        );
        let actual_state = self.inspect(&before_repository.workspace_path, &NoCancellation);
        if !result.is_success() {
            return to_failure(&result, actual_state.repository.clone());
        }
        if actual_state.is_success
            && actual_state
                .repository
                .as_ref()
                .is_some_and(GitRepositorySnapshot::is_repository)
        {
            actual_state
        } else {
            let message = actual_state
                .error_message
                .clone()
                .unwrap_or_else(|| "Git 初始化完成后未识别到仓库。".to_owned());
            return GitRepositoryOperationResult::failure(
                GitOperationFailureKind::CommandFailed,
                message,
                actual_state.repository,
            );
        }
    }

    pub fn clone<C: GitCancellation + ?Sized>(
        &self,
        source: &str,
        destination_path: &str,
        depth: Option<i32>,
        cancel: &C,
    ) -> GitRepositoryOperationResult {
        if source.trim().is_empty() {
            return GitRepositoryOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "克隆地址不能为空。",
                None,
            );
        }
        if depth.is_some_and(|value| value <= 0) {
            return GitRepositoryOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "浅克隆深度必须是正整数。",
                None,
            );
        }
        let Some((full_destination, parent)) = resolve_clone_destination(destination_path) else {
            let message = validate_clone_destination_error(destination_path);
            return GitRepositoryOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                message,
                None,
            );
        };
        let mut arguments: Vec<String> = vec!["clone".to_owned()];
        if let Some(clone_depth) = depth {
            arguments.push("--depth".to_owned());
            arguments.push(clone_depth.to_string());
        }
        arguments.push("--".to_owned());
        arguments.push(source.to_owned());
        arguments.push(full_destination.clone());
        let executable = self.runtime.executable().expect("构造时已校验");
        let result = self.runner.run(
            executable,
            &parent,
            &arguments,
            GitCommandMode::Network,
            cancel,
        );
        let actual_state = if Path::new(&full_destination).is_dir() {
            Some(self.inspect(&full_destination, &NoCancellation))
        } else {
            None
        };
        if !result.is_success() {
            return to_failure(&result, actual_state.and_then(|state| state.repository));
        }
        if let Some(state) = actual_state {
            if state.is_success
                && state
                    .repository
                    .as_ref()
                    .is_some_and(GitRepositorySnapshot::is_repository)
            {
                return state;
            }
            let message = state
                .error_message
                .clone()
                .unwrap_or_else(|| "Git 克隆完成后未识别到仓库。".to_owned());
            return GitRepositoryOperationResult::failure(
                GitOperationFailureKind::CommandFailed,
                message,
                state.repository,
            );
        }
        GitRepositoryOperationResult::failure(
            GitOperationFailureKind::CommandFailed,
            "Git 克隆完成后未识别到仓库。",
            None,
        )
    }
}

/// 由 `.git` 元数据目录中的真实标记判断进行中的操作。
pub fn detect_operation(git_directory: &str) -> GitOperationKind {
    let git_directory = Path::new(git_directory);
    if git_directory.join("rebase-merge").is_dir() || git_directory.join("rebase-apply").is_dir() {
        return GitOperationKind::Rebase;
    }
    if git_directory.join("MERGE_HEAD").is_file() {
        return GitOperationKind::Merge;
    }
    if git_directory.join("CHERRY_PICK_HEAD").is_file() {
        return GitOperationKind::CherryPick;
    }
    if git_directory.join("REVERT_HEAD").is_file() {
        return GitOperationKind::Revert;
    }
    let sequencer_todo = git_directory.join("sequencer").join("todo");
    if sequencer_todo.is_file() {
        if let Ok(contents) = fs::read_to_string(&sequencer_todo) {
            let first_action = contents.lines().next().unwrap_or("");
            return if first_action.starts_with("revert ") {
                GitOperationKind::Revert
            } else {
                GitOperationKind::CherryPick
            };
        }
    }
    if git_directory.join("BISECT_LOG").is_file() {
        GitOperationKind::Bisect
    } else {
        GitOperationKind::None
    }
}

fn resolve_existing_directory(workspace_path: &str) -> Option<String> {
    if workspace_path.trim().is_empty() {
        return None;
    }
    let full = normalize_full_path(workspace_path)?;
    if Path::new(&full).is_dir() {
        Some(full)
    } else {
        None
    }
}

fn validate_workspace_error(workspace_path: &str) -> &'static str {
    if workspace_path.trim().is_empty() {
        return "工作区路径不能为空。";
    }
    match normalize_full_path(workspace_path) {
        None => "工作区路径无效或不可访问。",
        Some(full) if !Path::new(&full).is_dir() => "工作区目录不存在。",
        Some(_) => "工作区路径无效或不可访问。",
    }
}

fn resolve_clone_destination(destination_path: &str) -> Option<(String, String)> {
    if destination_path.trim().is_empty() {
        return None;
    }
    let full_destination = normalize_full_path(destination_path)?;
    let parent = Path::new(&full_destination).parent()?;
    if parent.as_os_str().is_empty() || !parent.is_dir() {
        return None;
    }
    let parent_text = parent.to_string_lossy().into_owned();
    let destination = Path::new(&full_destination);
    if destination.is_file() {
        return None;
    }
    if destination.is_dir() {
        let mut entries = fs::read_dir(destination).ok()?;
        if entries.next().is_some() {
            return None;
        }
    }
    Some((full_destination, parent_text))
}

fn validate_clone_destination_error(destination_path: &str) -> &'static str {
    if destination_path.trim().is_empty() {
        return "克隆目标路径不能为空。";
    }
    let Some(full) = normalize_full_path(destination_path) else {
        return "克隆目标路径无效或不可访问。";
    };
    let destination = Path::new(&full);
    let Some(parent) = destination.parent() else {
        return "克隆目标的上级目录不存在。";
    };
    if parent.as_os_str().is_empty() || !parent.is_dir() {
        return "克隆目标的上级目录不存在。";
    }
    if destination.is_file() {
        return "克隆目标已被文件占用。";
    }
    if destination.is_dir()
        && fs::read_dir(destination)
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(true)
    {
        return "克隆目标目录必须为空。";
    }
    "克隆目标路径无效或不可访问。"
}

fn normalize_output_path(output: &str) -> String {
    let trimmed = output.trim();
    normalize_full_path(trimmed).unwrap_or_else(|| trimmed.to_owned())
}

fn to_failure(
    result: &GitCommandResult,
    repository: Option<GitRepositorySnapshot>,
) -> GitRepositoryOperationResult {
    GitRepositoryOperationResult::failure(
        result.failure_kind.normalized(),
        result.error_message.clone(),
        repository,
    )
}
