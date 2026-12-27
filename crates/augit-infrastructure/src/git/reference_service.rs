//! 分支与标签：读取、我的分支判定、创建/切换/重命名/删除与跟踪关系。

use augit_core::git::{
    GitActionResult, GitBranchInfo, GitMyBranchesResult, GitOperationFailureKind,
    GitReferenceResult, GitReferenceSnapshot, GitRepositorySnapshot, GitRuntimeInfo, GitTagInfo,
};

use super::cancel::{GitCancellation, NoCancellation};
use super::command_result::GitCommandMode;
use super::command_runner::GitCommandRunner;
use super::status_service::{working_tree_root, GitStatusService};

const FIELD_SEPARATOR: char = '\x1f';
const BRANCH_FORMAT: &str = "--format=%(refname)\x1f%(objectname)\x1f%(HEAD)\x1f%(upstream:short)\x1f%(subject)\x1f%(symref)";
const TAG_FORMAT: &str = "--format=%(refname:short)\x1f%(objectname)\x1f%(*objectname)\x1f%(objecttype)\x1f%(contents:subject)";

#[derive(Debug, Clone)]
pub struct GitReferenceService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
    status_service: GitStatusService,
}

impl GitReferenceService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        let runner =
            GitCommandRunner::with_limits(std::time::Duration::from_secs(30), 8 * 1024 * 1024);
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

    pub fn runtime(&self) -> &GitRuntimeInfo {
        &self.runtime
    }

    pub fn read<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitReferenceResult {
        let Some(root) = reference_root(repository) else {
            return GitReferenceResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "分支与标签管理只适用于具有工作区的 Git 仓库。",
            );
        };
        let branch_result = self.run(
            root,
            &["for-each-ref", BRANCH_FORMAT, "refs/heads", "refs/remotes"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !branch_result.is_success() {
            return reference_failure(&branch_result);
        }
        let tag_result = self.run(
            root,
            &["for-each-ref", TAG_FORMAT, "refs/tags"],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !tag_result.is_success() {
            return reference_failure(&tag_result);
        }
        if branch_result.is_output_truncated || tag_result.is_output_truncated {
            return GitReferenceResult::failure(
                GitOperationFailureKind::CommandFailed,
                "分支或标签列表超过 8 MB，已停止读取。",
            );
        }
        let (Some(branches), Some(tags)) = (
            parse_branches(&branch_result.standard_output),
            parse_tags(&tag_result.standard_output),
        ) else {
            return GitReferenceResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析分支或标签列表。",
            );
        };
        GitReferenceResult::success(GitReferenceSnapshot { branches, tags })
    }

    /// 分支的独占提交非空且全部由当前 Git 用户提交时才算“我的分支”。
    pub fn read_my_branches<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitMyBranchesResult {
        let Some(root) = reference_root(repository) else {
            return GitMyBranchesResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "分支与标签管理只适用于具有工作区的 Git 仓库。",
            );
        };
        let email = self.read_config(root, "user.email", cancel);
        let name = self.read_config(root, "user.name", cancel);
        let me = if email
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
        {
            email.unwrap_or_default()
        } else {
            name.unwrap_or_default()
        };
        if me.trim().is_empty() {
            return GitMyBranchesResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "没有配置 Git 用户（user.email／user.name），无法判断哪些分支属于你。",
            );
        }
        let references = self.read(repository, cancel);
        if !references.is_success {
            return GitMyBranchesResult::failure(
                references.failure_kind.normalized(),
                references
                    .error_message
                    .unwrap_or_else(|| "无法读取分支列表。".to_owned()),
            );
        }
        let snapshot = references.snapshot.expect("成功读取必带引用快照");
        let author_filter = format!("--author={}", regex::escape(&me));
        let mut mine = Vec::new();
        for branch in &snapshot.branches {
            let mut arguments: Vec<String> = vec![
                "rev-list".to_owned(),
                "--count".to_owned(),
                branch.commit_hash.clone(),
            ];
            let others: Vec<String> = snapshot
                .branches
                .iter()
                .filter(|other| other.name != branch.name)
                .filter(|other| other.commit_hash != branch.commit_hash)
                .map(|other| other.commit_hash.clone())
                .collect();
            if !others.is_empty() {
                arguments.push("--not".to_owned());
                arguments.extend(others);
            }
            let Some(total) = self.count_revisions(root, &arguments, cancel) else {
                continue;
            };
            if total <= 0 {
                continue;
            }
            let mut mine_arguments = arguments.clone();
            mine_arguments.push(author_filter.clone());
            if self.count_revisions(root, &mine_arguments, cancel) == Some(total) {
                mine.push(branch.name.clone());
            }
        }
        GitMyBranchesResult::success(Some(me), mine)
    }

    pub fn create_branch<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        branch_name: &str,
        start_point: Option<&str>,
        cancel: &C,
    ) -> GitActionResult {
        if let Some(error) = self.validate_branch_request(repository, branch_name, cancel) {
            return invalid_action(error);
        }
        let root = repository.repository_root.as_deref().unwrap_or_default();
        let mut arguments = vec!["branch".to_owned(), branch_name.to_owned()];
        if let Some(start_point) = start_point.filter(|value| !value.trim().is_empty()) {
            let Some(resolved) = self.resolve_revision(root, start_point, cancel) else {
                return invalid_action("创建分支的起点不存在或不是唯一提交。");
            };
            arguments.push(resolved);
        }
        self.run_mutation(repository, &arguments, GitCommandMode::LocalWrite, cancel)
    }

    pub fn create_tracking_branch<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        local_branch: &str,
        remote_branch: &str,
        cancel: &C,
    ) -> GitActionResult {
        let mut error = self.validate_branch_request(repository, local_branch, cancel);
        let root = repository.repository_root.as_deref().unwrap_or_default();
        if error.is_none() && self.resolve_revision(root, remote_branch, cancel).is_none() {
            error = Some("指定分支或引用不存在。".to_owned());
        }
        if let Some(error) = error {
            return invalid_action(error);
        }
        self.run_mutation(
            repository,
            &[
                "switch".to_owned(),
                "--track".to_owned(),
                "-c".to_owned(),
                local_branch.to_owned(),
                remote_branch.to_owned(),
            ],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn switch_branch<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        branch_name: &str,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = reference_root(repository) else {
            return invalid_action("分支与标签管理只适用于具有工作区的 Git 仓库。");
        };
        if self.resolve_revision(root, branch_name, cancel).is_none() {
            return invalid_action("指定分支或引用不存在。");
        }
        self.run_mutation(
            repository,
            &["switch".to_owned(), branch_name.to_owned()],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn checkout_reference<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        reference: &str,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = reference_root(repository) else {
            return invalid_action("分支与标签管理只适用于具有工作区的 Git 仓库。");
        };
        let Some(resolved) = self.resolve_revision(root, reference, cancel) else {
            return invalid_action("指定标签或版本不存在，或不是唯一提交。");
        };
        self.run_mutation(
            repository,
            &["switch".to_owned(), "--detach".to_owned(), resolved],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn rename_branch<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        current_name: &str,
        new_name: &str,
        cancel: &C,
    ) -> GitActionResult {
        let mut error = self.validate_branch_request(repository, new_name, cancel);
        let root = repository.repository_root.as_deref().unwrap_or_default();
        if error.is_none() && self.resolve_revision(root, current_name, cancel).is_none() {
            error = Some("指定分支或引用不存在。".to_owned());
        }
        if let Some(error) = error {
            return invalid_action(error);
        }
        self.run_mutation(
            repository,
            &[
                "branch".to_owned(),
                "-m".to_owned(),
                current_name.to_owned(),
                new_name.to_owned(),
            ],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn delete_branch<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        branch_name: &str,
        force: bool,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = reference_root(repository) else {
            return invalid_action("分支与标签管理只适用于具有工作区的 Git 仓库。");
        };
        if self.resolve_revision(root, branch_name, cancel).is_none() {
            return invalid_action("指定分支或引用不存在。");
        }
        self.run_mutation(
            repository,
            &[
                "branch".to_owned(),
                if force { "-D" } else { "-d" }.to_owned(),
                branch_name.to_owned(),
            ],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn set_tracking<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        local_branch: &str,
        upstream: &str,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = reference_root(repository) else {
            return invalid_action("分支与标签管理只适用于具有工作区的 Git 仓库。");
        };
        if self.resolve_revision(root, local_branch, cancel).is_none()
            || self.resolve_revision(root, upstream, cancel).is_none()
        {
            return invalid_action("指定分支或引用不存在。");
        }
        self.run_mutation(
            repository,
            &[
                "branch".to_owned(),
                format!("--set-upstream-to={upstream}"),
                local_branch.to_owned(),
            ],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn unset_tracking<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        local_branch: &str,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = reference_root(repository) else {
            return invalid_action("分支与标签管理只适用于具有工作区的 Git 仓库。");
        };
        if self.resolve_revision(root, local_branch, cancel).is_none() {
            return invalid_action("指定分支或引用不存在。");
        }
        self.run_mutation(
            repository,
            &[
                "branch".to_owned(),
                "--unset-upstream".to_owned(),
                local_branch.to_owned(),
            ],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn create_tag<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        tag_name: &str,
        target_revision: Option<&str>,
        message: Option<&str>,
        cancel: &C,
    ) -> GitActionResult {
        if let Some(error) = self.validate_tag_request(repository, tag_name, cancel) {
            return invalid_action(error);
        }
        let root = repository.repository_root.as_deref().unwrap_or_default();
        let mut target = None;
        if let Some(value) = target_revision.filter(|value| !value.trim().is_empty()) {
            let Some(resolved) = self.resolve_revision(root, value, cancel) else {
                return invalid_action("标签目标不存在或不是唯一提交。");
            };
            target = Some(resolved);
        }
        let mut arguments: Vec<String> = vec!["tag".to_owned()];
        if let Some(message) = message.filter(|value| !value.trim().is_empty()) {
            arguments.push("-a".to_owned());
            arguments.push(tag_name.to_owned());
            if let Some(target) = target.as_ref() {
                arguments.push(target.clone());
            }
            arguments.push("-m".to_owned());
            arguments.push(message.to_owned());
        } else {
            arguments.push(tag_name.to_owned());
            if let Some(target) = target.as_ref() {
                arguments.push(target.clone());
            }
        }
        self.run_mutation(repository, &arguments, GitCommandMode::LocalWrite, cancel)
    }

    pub fn delete_local_tag<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        tag_name: &str,
        cancel: &C,
    ) -> GitActionResult {
        if let Some(error) = self.validate_existing_tag(repository, tag_name, cancel) {
            return invalid_action(error);
        }
        self.run_mutation(
            repository,
            &["tag".to_owned(), "-d".to_owned(), tag_name.to_owned()],
            GitCommandMode::LocalWrite,
            cancel,
        )
    }

    pub fn push_tag<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        remote_name: &str,
        tag_name: &str,
        cancel: &C,
    ) -> GitActionResult {
        self.run_tag_network_operation(repository, remote_name, tag_name, false, cancel)
    }

    pub fn delete_remote_tag<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        remote_name: &str,
        tag_name: &str,
        cancel: &C,
    ) -> GitActionResult {
        self.run_tag_network_operation(repository, remote_name, tag_name, true, cancel)
    }

    fn run_tag_network_operation<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        remote_name: &str,
        tag_name: &str,
        delete: bool,
        cancel: &C,
    ) -> GitActionResult {
        if let Some(error) = self.validate_existing_tag(repository, tag_name, cancel) {
            return invalid_action(error);
        }
        if !is_safe_token(remote_name) {
            return invalid_action("Remote 名称无效。");
        }
        let refspec = if delete {
            format!(":refs/tags/{tag_name}")
        } else {
            format!("refs/tags/{tag_name}:refs/tags/{tag_name}")
        };
        self.run_mutation(
            repository,
            &["push".to_owned(), remote_name.to_owned(), refspec],
            GitCommandMode::Network,
            cancel,
        )
    }

    fn validate_branch_request<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        branch_name: &str,
        cancel: &C,
    ) -> Option<String> {
        let Some(root) = reference_root(repository) else {
            return Some("分支与标签管理只适用于具有工作区的 Git 仓库。".to_owned());
        };
        if !is_safe_token(branch_name) {
            return Some("分支名称无效。".to_owned());
        }
        let result = self.run(
            root,
            &["check-ref-format", "--branch", branch_name],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if result.is_success() {
            None
        } else {
            Some("分支名称不符合 Git 规则。".to_owned())
        }
    }

    fn validate_tag_request<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        tag_name: &str,
        cancel: &C,
    ) -> Option<String> {
        let Some(root) = reference_root(repository) else {
            return Some("分支与标签管理只适用于具有工作区的 Git 仓库。".to_owned());
        };
        if !is_safe_token(tag_name) {
            return Some("标签名称无效。".to_owned());
        }
        let full = format!("refs/tags/{tag_name}");
        let result = self.run(
            root,
            &["check-ref-format", &full],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if result.is_success() {
            None
        } else {
            Some("标签名称不符合 Git 规则。".to_owned())
        }
    }

    fn validate_existing_tag<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        tag_name: &str,
        cancel: &C,
    ) -> Option<String> {
        if let Some(error) = self.validate_tag_request(repository, tag_name, cancel) {
            return Some(error);
        }
        let root = reference_root(repository)?;
        let full = format!("refs/tags/{tag_name}");
        let result = self.run(
            root,
            &["show-ref", "--verify", "--quiet", &full],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if result.is_success() {
            None
        } else {
            Some("指定本地标签不存在。".to_owned())
        }
    }

    fn resolve_revision<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        revision: &str,
        cancel: &C,
    ) -> Option<String> {
        if !is_safe_token(revision) {
            return None;
        }
        let value = format!("{revision}^{{commit}}");
        let result = self.run(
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
            null_if_empty(&result.standard_output)
        } else {
            None
        }
    }

    fn run_mutation<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        arguments: &[String],
        mode: GitCommandMode,
        cancel: &C,
    ) -> GitActionResult {
        let Some(root) = reference_root(repository) else {
            return invalid_action("分支与标签管理只适用于具有工作区的 Git 仓库。");
        };
        let result = self.run(root, arguments, mode, cancel);
        let actual_status = self.status_service.read(repository, &NoCancellation);
        let snapshot = if actual_status.is_success {
            actual_status.snapshot
        } else {
            None
        };
        if result.is_success() {
            GitActionResult::success(snapshot)
        } else {
            GitActionResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
                snapshot,
            )
        }
    }

    fn read_config<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        key: &str,
        cancel: &C,
    ) -> Option<String> {
        let result = self.run(
            root,
            &["config", "--get", key],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if result.is_success() {
            let value = result.standard_output.trim_end_matches(['\r', '\n']);
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_owned())
            }
        } else {
            None
        }
    }

    fn count_revisions<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        arguments: &[String],
        cancel: &C,
    ) -> Option<i64> {
        let result = self.run(root, arguments, GitCommandMode::LocalQuery, cancel);
        if !result.is_success() {
            return None;
        }
        result.standard_output.trim().parse::<i64>().ok()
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

fn reference_root(repository: &GitRepositorySnapshot) -> Option<&str> {
    working_tree_root(repository)
}

fn invalid_action(message: impl Into<String>) -> GitActionResult {
    GitActionResult::failure(GitOperationFailureKind::InvalidRequest, message, None)
}

fn reference_failure(result: &super::command_result::GitCommandResult) -> GitReferenceResult {
    GitReferenceResult::failure(
        result.failure_kind.normalized(),
        result.error_message.clone(),
    )
}

fn is_safe_token(value: &str) -> bool {
    !value.trim().is_empty() && !value.starts_with('-') && !value.contains(['\0', '\r', '\n'])
}

fn null_if_empty(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// 解析 `for-each-ref` 分支输出；字段数量不符返回 `None`。
pub fn parse_branches(output: &str) -> Option<Vec<GitBranchInfo>> {
    let mut branches = Vec::new();
    for raw_line in output.split('\n').filter(|line| !line.is_empty()) {
        let line = raw_line.trim_end_matches('\r');
        let fields: Vec<&str> = line.split(FIELD_SEPARATOR).collect();
        if fields.len() != 6 {
            return None;
        }
        if !fields[5].is_empty() {
            continue;
        }
        let is_remote = fields[0].starts_with("refs/remotes/");
        let name = if is_remote {
            &fields[0]["refs/remotes/".len()..]
        } else if fields[0].starts_with("refs/heads/") {
            &fields[0]["refs/heads/".len()..]
        } else {
            fields[0]
        };
        branches.push(GitBranchInfo {
            name: name.to_owned(),
            full_name: fields[0].to_owned(),
            is_remote,
            is_current: fields[2] == "*",
            upstream: null_if_empty(fields[3]),
            commit_hash: fields[1].to_owned(),
            subject: fields[4].to_owned(),
        });
    }
    branches.sort_by(|left, right| {
        left.is_remote
            .cmp(&right.is_remote)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Some(branches)
}

/// 解析 `for-each-ref` 标签输出；字段数量不符返回 `None`。
pub fn parse_tags(output: &str) -> Option<Vec<GitTagInfo>> {
    let mut tags = Vec::new();
    for raw_line in output.split('\n').filter(|line| !line.is_empty()) {
        let line = raw_line.trim_end_matches('\r');
        let fields: Vec<&str> = line.split(FIELD_SEPARATOR).collect();
        if fields.len() != 5 {
            return None;
        }
        let annotated = fields[3] == "tag";
        let commit_hash = if annotated && !fields[2].is_empty() {
            fields[2]
        } else {
            fields[1]
        };
        tags.push(GitTagInfo {
            name: fields[0].to_owned(),
            commit_hash: commit_hash.to_owned(),
            is_annotated: annotated,
            message: null_if_empty(fields[4]),
        });
    }
    tags.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Some(tags)
}
