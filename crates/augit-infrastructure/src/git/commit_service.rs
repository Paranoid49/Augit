//! 提交读取、仓库规则识别与按选中文件创建提交。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use augit_core::git::{
    validate_conventional_commit, GitChangeGroup, GitChangedFile, GitCommitMessageResult,
    GitCommitMessageSource, GitCommitPolicy, GitCommitPolicyResult, GitCommitRequest,
    GitCommitResult, GitOperationFailureKind, GitRepositorySnapshot, GitRuntimeInfo,
    GitStatusSnapshot,
};

use super::cancel::{GitCancellation, NoCancellation};
use super::command_result::GitCommandMode;
use super::command_runner::GitCommandRunner;
use super::status_service::{working_tree_root, GitStatusService};

const MAXIMUM_PACKAGE_JSON_BYTES: u64 = 1024 * 1024;
const COMMITLINT_CONFIGURATION_NAMES: &[&str] = &[
    "commitlint.config.js",
    "commitlint.config.cjs",
    "commitlint.config.mjs",
    "commitlint.config.ts",
    ".commitlintrc",
    ".commitlintrc.json",
    ".commitlintrc.yaml",
    ".commitlintrc.yml",
    ".commitlintrc.js",
    ".commitlintrc.cjs",
];

#[derive(Debug, Clone)]
pub struct GitCommitService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
    status_service: GitStatusService,
}

impl GitCommitService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        let runner = GitCommandRunner::new();
        let status_service = GitStatusService::new(runtime.clone())?;
        Self::with_runner(runtime, runner, status_service)
    }

    pub fn with_runner(
        runtime: GitRuntimeInfo,
        runner: GitCommandRunner,
        status_service: GitStatusService,
    ) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self {
            runtime,
            runner,
            status_service,
        })
    }

    pub fn read_last_commit_message<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitCommitMessageResult {
        let Some(root) = working_tree_root(repository) else {
            return GitCommitMessageResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "读取上一次提交信息只适用于具有工作区的 Git 仓库。",
            );
        };
        let executable = self.runtime.executable().expect("构造时已校验");
        let result = self.runner.run(
            executable,
            root,
            &["log", "-1", "--format=%B", "HEAD"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return GitCommitMessageResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        let message = result
            .standard_output
            .trim_end_matches(['\r', '\n'])
            .to_owned();
        if message.is_empty() {
            return GitCommitMessageResult::failure(
                GitOperationFailureKind::CommandFailed,
                "上一次提交没有可用的提交信息。",
            );
        }
        GitCommitMessageResult::success(message)
    }

    pub fn read_policy<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitCommitPolicyResult {
        let Some(root) = working_tree_root(repository) else {
            return GitCommitPolicyResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "提交只适用于具有工作区的 Git 仓库。",
            );
        };
        let executable = self.runtime.executable().expect("构造时已校验");
        let hook_result = self.runner.run(
            executable,
            root,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "hooks/commit-msg",
            ],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !hook_result.is_success() {
            return GitCommitPolicyResult::failure(
                hook_result.failure_kind.normalized(),
                hook_result.error_message,
            );
        }
        let hook_path = hook_result.standard_output.trim();
        let has_hook = !hook_path.is_empty() && Path::new(hook_path).is_file();
        let has_commitlint = has_commitlint_configuration(root);
        GitCommitPolicyResult::success(GitCommitPolicy {
            has_commit_message_hook: has_hook,
            has_commitlint_configuration: has_commitlint,
        })
    }

    pub fn commit<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        request: &GitCommitRequest,
        cancel: &C,
    ) -> GitCommitResult {
        let Some(root) = working_tree_root(repository) else {
            return GitCommitResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "提交只适用于具有工作区的 Git 仓库。",
                None,
            );
        };
        let mut seen = HashSet::new();
        let selected_paths: Vec<String> = request
            .selected_relative_paths
            .iter()
            .filter(|path| !path.trim().is_empty())
            .filter(|path| seen.insert(path.to_lowercase()))
            .cloned()
            .collect();
        if selected_paths.is_empty() && !request.amend {
            return GitCommitResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "请至少选择一个要提交的文件。",
                None,
            );
        }
        if request.message.trim().is_empty() {
            return GitCommitResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "提交信息不能为空。",
                None,
            );
        }
        let before = self.status_service.read(repository, cancel);
        if !before.is_success {
            return GitCommitResult::failure(
                before.failure_kind.normalized(),
                before.error_message.unwrap_or_default(),
                None,
            );
        }
        let before_snapshot = before.snapshot.clone();
        let snapshot = before.snapshot.expect("成功状态必带快照");
        let current_files: HashMap<String, GitChangedFile> = snapshot
            .files
            .iter()
            .map(|file| (file.relative_path.to_lowercase(), file.clone()))
            .collect();
        let mut selected_files: Vec<GitChangedFile> = Vec::new();
        for selected_path in &selected_paths {
            let normalized = selected_path.replace('\\', "/");
            let Some(file) = current_files.get(&normalized.to_lowercase()) else {
                return GitCommitResult::failure(
                    GitOperationFailureKind::InvalidRequest,
                    format!("文件 {selected_path} 已不在 Changes 中，请刷新后重新选择。"),
                    before_snapshot,
                );
            };
            selected_files.push(file.clone());
        }
        if request.amend && !self.has_head(root, cancel) {
            return GitCommitResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "当前仓库还没有可 Amend 的提交。",
                before_snapshot,
            );
        }
        let policy = self.read_policy(repository, cancel);
        if !policy.is_success {
            return GitCommitResult::failure(
                policy.failure_kind,
                policy.error_message.unwrap_or_default(),
                before_snapshot,
            );
        }
        let policy_value = policy.policy.expect("成功读取必带策略");
        if !policy_value.uses_repository_rules()
            && request.message_source == GitCommitMessageSource::UserInput
        {
            let validation = validate_conventional_commit(Some(&request.message));
            if !validation.is_valid {
                return GitCommitResult::failure(
                    GitOperationFailureKind::InvalidRequest,
                    validation.error_message.unwrap_or_default(),
                    before_snapshot,
                );
            }
        }
        let executable = self.runtime.executable().expect("构造时已校验");
        let untracked_paths: Vec<String> = selected_files
            .iter()
            .filter(|file| {
                file.group == GitChangeGroup::UnversionedFiles || file.work_tree_status == '?'
            })
            .map(|file| file.relative_path.clone())
            .collect();
        if !untracked_paths.is_empty() {
            let mut arguments: Vec<String> = vec!["add".to_owned(), "--".to_owned()];
            arguments.extend(untracked_paths);
            let add_result = self.runner.run(
                executable,
                root,
                &arguments,
                GitCommandMode::LocalWrite,
                cancel,
            );
            if !add_result.is_success() {
                return self.command_failure_with_actual_status(repository, &add_result);
            }
        }
        let mut commit_arguments: Vec<String> = vec![
            "commit".to_owned(),
            "--only".to_owned(),
            "--cleanup=strip".to_owned(),
            "--file=-".to_owned(),
        ];
        if request.amend {
            commit_arguments.push("--amend".to_owned());
        }
        if !selected_files.is_empty() {
            commit_arguments.push("--".to_owned());
            for file in &selected_files {
                if let Some(original) = file
                    .original_relative_path
                    .as_deref()
                    .filter(|path| !path.trim().is_empty())
                {
                    commit_arguments.push(original.to_owned());
                }
                commit_arguments.push(file.relative_path.clone());
            }
        }
        let commit_result = self.runner.run_with_standard_input(
            executable,
            root,
            &commit_arguments,
            GitCommandMode::LocalWrite,
            &request.message,
            cancel,
        );
        if !commit_result.is_success() {
            return self.command_failure_with_actual_status(repository, &commit_result);
        }
        let hash_result = self.runner.run(
            executable,
            root,
            &["rev-parse", "--verify", "HEAD"],
            GitCommandMode::LocalQuery,
            &NoCancellation,
        );
        if !hash_result.is_success() {
            return self.command_failure_with_actual_status(repository, &hash_result);
        }
        let actual = self.status_service.read(repository, &NoCancellation);
        if actual.is_success {
            GitCommitResult::success(
                hash_result.standard_output.trim().to_owned(),
                actual.snapshot.expect("成功状态必带快照"),
            )
        } else {
            GitCommitResult::failure(
                actual.failure_kind,
                format!(
                    "提交已完成，但无法刷新仓库状态：{}",
                    actual.error_message.unwrap_or_default()
                ),
                None,
            )
        }
    }

    fn has_head<C: GitCancellation + ?Sized>(&self, root: &str, cancel: &C) -> bool {
        let executable = self.runtime.executable().expect("构造时已校验");
        self.runner
            .run(
                executable,
                root,
                &["rev-parse", "--verify", "HEAD"],
                GitCommandMode::LocalQuery,
                cancel,
            )
            .is_success()
    }

    fn command_failure_with_actual_status(
        &self,
        repository: &GitRepositorySnapshot,
        command_result: &super::command_result::GitCommandResult,
    ) -> GitCommitResult {
        let actual = self.status_service.read(repository, &NoCancellation);
        let actual_snapshot: Option<GitStatusSnapshot> = if actual.is_success {
            actual.snapshot
        } else {
            None
        };
        GitCommitResult::failure(
            command_result.failure_kind.normalized(),
            command_result.error_message.clone(),
            actual_snapshot,
        )
    }
}

fn has_commitlint_configuration(repository_root: &str) -> bool {
    let root = Path::new(repository_root);
    if COMMITLINT_CONFIGURATION_NAMES
        .iter()
        .any(|name| root.join(name).is_file())
    {
        return true;
    }
    let package_path = root.join("package.json");
    let Ok(metadata) = fs::metadata(&package_path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > MAXIMUM_PACKAGE_JSON_BYTES {
        return false;
    }
    let Ok(bytes) = fs::read(&package_path) else {
        return false;
    };
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .is_some_and(|object| object.contains_key("commitlint"))
}
