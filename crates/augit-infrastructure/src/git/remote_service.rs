//! Remote 配置、fetch/pull/push、按分支取回与 Push 预览。

use std::collections::HashMap;

use augit_core::git::{
    GitOperationFailureKind, GitPullMode, GitPushCommitPreview, GitPushPreview,
    GitPushPreviewResult, GitRemoteInfo, GitRemoteListResult, GitRemoteOperationResult,
    GitRepositoryKind, GitRepositorySnapshot, GitRuntimeInfo, GitStatusSnapshot,
};

use super::cancel::{GitCancellation, NoCancellation};
use super::command_result::{GitCommandMode, GitCommandResult};
use super::command_runner::GitCommandRunner;
use super::status_service::GitStatusService;

#[derive(Debug, Clone)]
pub struct GitRemoteService {
    runtime: GitRuntimeInfo,
    runner: GitCommandRunner,
    status_service: GitStatusService,
}

impl GitRemoteService {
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

    pub fn read_remotes<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitRemoteListResult {
        let Some(root) = working_root(repository) else {
            return GitRemoteListResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "远端管理只适用于具有工作区的 Git 仓库。",
            );
        };
        let result = self.run(root, &["remote", "-v"], GitCommandMode::LocalQuery, cancel);
        if !result.is_success() {
            return GitRemoteListResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        let Some(remotes) = parse_remotes(&result.standard_output) else {
            return GitRemoteListResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析 Git remote 列表。",
            );
        };
        GitRemoteListResult::success(remotes)
    }

    pub fn add_remote<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        name: &str,
        fetch_url: &str,
        push_url: Option<&str>,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        if let Some(error) = validate_remote_request(repository, Some(name), Some(fetch_url), false)
        {
            return remote_invalid(error);
        }
        let root = repository.repository_root.as_deref().unwrap_or_default();
        let add_result = self.run(
            root,
            &["remote", "add", name, fetch_url],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if !add_result.is_success() {
            return self.mutation_failure(repository, &add_result);
        }
        if let Some(push_url) = push_url.filter(|value| !value.trim().is_empty()) {
            if push_url != fetch_url {
                let push_result = self.run(
                    root,
                    &["remote", "set-url", "--push", name, push_url],
                    GitCommandMode::LocalWrite,
                    cancel,
                );
                if !push_result.is_success() {
                    return self.mutation_failure(repository, &push_result);
                }
            }
        }
        self.read_actual_remote_state(repository)
    }

    pub fn update_remote<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        current_name: &str,
        new_name: &str,
        fetch_url: &str,
        push_url: Option<&str>,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        let error = validate_remote_request(repository, Some(current_name), Some(fetch_url), false)
            .or_else(|| validate_name(Some(new_name), "新的 remote 名称"));
        if let Some(error) = error {
            return remote_invalid(error);
        }
        let root = repository.repository_root.as_deref().unwrap_or_default();
        let mut active_name = current_name.to_owned();
        if current_name != new_name {
            let rename_result = self.run(
                root,
                &["remote", "rename", current_name, new_name],
                GitCommandMode::LocalWrite,
                cancel,
            );
            if !rename_result.is_success() {
                return self.mutation_failure(repository, &rename_result);
            }
            active_name = new_name.to_owned();
        }
        let fetch_result = self.run(
            root,
            &["remote", "set-url", &active_name, fetch_url],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if !fetch_result.is_success() {
            return self.mutation_failure(repository, &fetch_result);
        }
        let push_value = push_url.unwrap_or(fetch_url);
        let push_result = self.run(
            root,
            &["remote", "set-url", "--push", &active_name, push_value],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if !push_result.is_success() {
            return self.mutation_failure(repository, &push_result);
        }
        self.read_actual_remote_state(repository)
    }

    pub fn delete_remote<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        name: &str,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        if let Some(error) = validate_remote_request(repository, Some(name), None, false) {
            return remote_invalid(error);
        }
        let root = repository.repository_root.as_deref().unwrap_or_default();
        let result = self.run(
            root,
            &["remote", "remove", name],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if result.is_success() {
            self.read_actual_remote_state(repository)
        } else {
            self.mutation_failure(repository, &result)
        }
    }

    pub fn set_tracking<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        local_branch: &str,
        remote_name: &str,
        remote_branch: &str,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        let error = validate_remote_request(repository, Some(remote_name), None, false)
            .or_else(|| validate_name(Some(local_branch), "本地分支名称"))
            .or_else(|| validate_name(Some(remote_branch), "远端分支名称"));
        if let Some(error) = error {
            return remote_invalid(error);
        }
        let root = repository.repository_root.as_deref().unwrap_or_default();
        let result = self.run(
            root,
            &[
                "branch".to_owned(),
                format!("--set-upstream-to={remote_name}/{remote_branch}"),
                local_branch.to_owned(),
            ],
            GitCommandMode::LocalWrite,
            cancel,
        );
        if result.is_success() {
            self.read_actual_remote_state(repository)
        } else {
            self.mutation_failure(repository, &result)
        }
    }

    pub fn fetch<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        remote_name: Option<&str>,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        if let Some(error) = validate_remote_request(repository, remote_name, None, true) {
            return remote_invalid(error);
        }
        let mut arguments: Vec<String> = vec!["fetch".to_owned()];
        if let Some(remote) = remote_name.filter(|value| !value.trim().is_empty()) {
            arguments.push(remote.to_owned());
        }
        self.run_network_operation(repository, &arguments, cancel)
    }

    pub fn fetch_branch<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        local_branch: &str,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        let validation = validate_remote_request(repository, None, None, true)
            .or_else(|| validate_name(Some(local_branch), "分支名称"));
        if let Some(error) = validation {
            return remote_invalid(error);
        }
        let root = repository.repository_root.as_deref().unwrap_or_default();
        let ref_name = format!("refs/heads/{local_branch}");
        let upstream_result = self.run(
            root,
            &["for-each-ref", "--format=%(upstream:short)", &ref_name],
            GitCommandMode::LocalQuery,
            cancel,
        );
        let upstream = if upstream_result.is_success() {
            upstream_result.standard_output.trim().to_owned()
        } else {
            String::new()
        };
        if !upstream_result.is_success() || upstream.is_empty() {
            return GitRemoteOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                format!("分支 {local_branch} 没有配置跟踪的远端分支。"),
                None,
                None,
            );
        }
        let Some((remote_name, remote_branch)) = upstream.split_once('/') else {
            return GitRemoteOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                format!("无法从跟踪引用 {upstream} 解析远端与远端分支。"),
                None,
                None,
            );
        };
        if remote_name.is_empty() || remote_branch.is_empty() {
            return GitRemoteOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                format!("无法从跟踪引用 {upstream} 解析远端与远端分支。"),
                None,
                None,
            );
        }
        let remote_error = validate_name(Some(remote_name), "远端名称")
            .or_else(|| validate_name(Some(remote_branch), "远端分支名称"));
        if let Some(error) = remote_error {
            return remote_invalid(error);
        }
        let refspec = format!("refs/heads/{remote_branch}:refs/heads/{local_branch}");
        self.run_network_operation(
            repository,
            &["fetch".to_owned(), remote_name.to_owned(), refspec],
            cancel,
        )
    }

    pub fn pull<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        mode: GitPullMode,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        if working_root(repository).is_none() {
            return GitRemoteOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "pull 只适用于具有工作区的 Git 仓库。",
                None,
                None,
            );
        }
        let mut arguments: Vec<String> = vec!["pull".to_owned()];
        match mode {
            GitPullMode::RepositoryConfigured => {}
            GitPullMode::Merge => arguments.push("--no-rebase".to_owned()),
            GitPullMode::Rebase => arguments.push("--rebase".to_owned()),
            GitPullMode::FastForwardOnly => arguments.push("--ff-only".to_owned()),
        }
        self.run_network_operation(repository, &arguments, cancel)
    }

    pub fn push<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        remote_name: Option<&str>,
        branch_name: Option<&str>,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        let mut error = validate_remote_request(repository, remote_name, None, true);
        if error.is_none() && branch_name.is_some_and(|value| !value.trim().is_empty()) {
            error = validate_name(branch_name, "分支名称");
            if remote_name.is_none_or(|value| value.trim().is_empty()) {
                error.get_or_insert_with(|| "指定推送分支时必须同时指定 remote。".to_owned());
            }
        }
        if let Some(error) = error {
            return remote_invalid(error);
        }
        let mut arguments: Vec<String> = vec!["push".to_owned()];
        if let Some(remote) = remote_name.filter(|value| !value.trim().is_empty()) {
            arguments.push(remote.to_owned());
        }
        if let Some(branch) = branch_name.filter(|value| !value.trim().is_empty()) {
            arguments.push(branch.to_owned());
        }
        self.run_network_operation(repository, &arguments, cancel)
    }

    pub fn push_ref<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        remote_name: &str,
        local_reference: &str,
        remote_reference: &str,
        cancel: &C,
    ) -> GitRemoteOperationResult {
        let error = validate_remote_request(repository, Some(remote_name), None, false)
            .or_else(|| validate_push_reference(Some(local_reference), "本地引用"))
            .or_else(|| validate_push_reference(Some(remote_reference), "远端引用"));
        if let Some(error) = error {
            return remote_invalid(error);
        }
        let refspec = format!("{local_reference}:{remote_reference}");
        self.run_network_operation(
            repository,
            &["push".to_owned(), remote_name.to_owned(), refspec],
            cancel,
        )
    }

    pub fn read_push_preview<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        local_reference: Option<&str>,
        cancel: &C,
    ) -> GitPushPreviewResult {
        let Some(root) = working_root(repository) else {
            return GitPushPreviewResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Push 预览只适用于具有工作区的 Git 仓库。",
                false,
                None,
            );
        };
        let resolved_local_reference =
            if local_reference.is_none_or(|value| value.trim().is_empty()) {
                let branch_result = self.run(
                    root,
                    &["symbolic-ref", "--quiet", "HEAD"],
                    GitCommandMode::LocalQuery,
                    cancel,
                );
                if !branch_result.is_success() {
                    return GitPushPreviewResult::failure(
                        GitOperationFailureKind::InvalidRequest,
                        "当前处于 detached HEAD，不能生成 Push 目标。",
                        false,
                        None,
                    );
                }
                branch_result.standard_output.trim().to_owned()
            } else {
                normalize_push_reference(local_reference.unwrap_or_default())
            };
        if let Some(error) = validate_push_reference(Some(&resolved_local_reference), "本地引用")
        {
            return GitPushPreviewResult::failure(
                GitOperationFailureKind::InvalidRequest,
                error,
                false,
                None,
            );
        }
        let verify_value = format!("{resolved_local_reference}^{{commit}}");
        let verify_result = self.run(
            root,
            &["rev-parse", "--verify", "--quiet", &verify_value],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !verify_result.is_success() {
            return GitPushPreviewResult::failure(
                GitOperationFailureKind::InvalidRequest,
                format!(
                    "本地引用不存在：{}",
                    short_reference(&resolved_local_reference)
                ),
                false,
                None,
            );
        }
        let is_tag = resolved_local_reference.starts_with("refs/tags/");
        let local_name = short_reference(&resolved_local_reference);
        let mut upstream = String::new();
        if !is_tag {
            let upstream_result = self.run(
                root,
                &[
                    "for-each-ref",
                    "--format=%(upstream:short)",
                    &resolved_local_reference,
                ],
                GitCommandMode::LocalQuery,
                cancel,
            );
            if upstream_result.is_success() {
                upstream = upstream_result.standard_output.trim().to_owned();
            }
        }
        let mut remote = String::new();
        let mut remote_name = local_name.clone();
        if let Some((upstream_remote, upstream_branch)) = upstream.split_once('/') {
            if !upstream_remote.is_empty() {
                remote = upstream_remote.to_owned();
                remote_name = upstream_branch.to_owned();
            }
        }
        if remote.is_empty() {
            let remotes = self.read_remotes(repository, cancel);
            if !remotes.is_success || remotes.remotes.as_ref().is_none_or(Vec::is_empty) {
                return GitPushPreviewResult::failure(
                    GitOperationFailureKind::InvalidRequest,
                    "当前仓库未配置远端，请先定义远端。",
                    true,
                    Some(resolved_local_reference),
                );
            }
            remote = remotes.remotes.expect("成功读取必带远端列表")[0]
                .name
                .clone();
        }
        let remote_reference = if is_tag {
            format!("refs/tags/{remote_name}")
        } else {
            format!("refs/heads/{remote_name}")
        };
        let mut revision_range = resolved_local_reference.clone();
        let max_commits = if is_tag { 1 } else { 100 };
        if !is_tag {
            let remote_tracking_reference = format!("refs/remotes/{remote}/{remote_name}");
            let remote_branch_result = self.run(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &remote_tracking_reference,
                ],
                GitCommandMode::LocalQuery,
                cancel,
            );
            if remote_branch_result.is_success() {
                revision_range = format!("{remote_tracking_reference}..{resolved_local_reference}");
            }
        }
        let max_count = format!("--max-count={max_commits}");
        let log_result = self.run(
            root,
            &["log", "--format=%H%x1f%s", &max_count, &revision_range],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !log_result.is_success() {
            return GitPushPreviewResult::failure(
                log_result.failure_kind.normalized(),
                log_result.error_message,
                false,
                None,
            );
        }
        let mut commits = Vec::new();
        for raw_line in log_result
            .standard_output
            .split('\n')
            .filter(|line| !line.is_empty())
        {
            let line = raw_line.trim_end_matches('\r');
            if let Some((hash, subject)) = line.split_once('\x1f') {
                commits.push(GitPushCommitPreview {
                    hash: hash.to_owned(),
                    subject: subject.to_owned(),
                });
            }
        }
        GitPushPreviewResult::success(GitPushPreview {
            local_reference: resolved_local_reference,
            remote_name: remote,
            remote_reference,
            commits,
        })
    }

    fn run_network_operation<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        arguments: &[String],
        cancel: &C,
    ) -> GitRemoteOperationResult {
        let Some(root) = working_root(repository) else {
            return GitRemoteOperationResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "远程操作只适用于具有工作区的 Git 仓库。",
                None,
                None,
            );
        };
        let result = self.run(root, arguments, GitCommandMode::Network, cancel);
        let actual_status = self.status_service.read(repository, &NoCancellation);
        let snapshot = if actual_status.is_success {
            actual_status.snapshot
        } else {
            None
        };
        if result.is_success() {
            GitRemoteOperationResult::success(None, snapshot)
        } else {
            GitRemoteOperationResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
                None,
                snapshot,
            )
        }
    }

    fn read_actual_remote_state(
        &self,
        repository: &GitRepositorySnapshot,
    ) -> GitRemoteOperationResult {
        let remotes = self.read_remotes(repository, &NoCancellation);
        let status = self.status_service.read(repository, &NoCancellation);
        let snapshot: Option<GitStatusSnapshot> = if status.is_success {
            status.snapshot
        } else {
            None
        };
        if remotes.is_success {
            GitRemoteOperationResult::success(remotes.remotes, snapshot)
        } else {
            GitRemoteOperationResult::failure(
                remotes.failure_kind,
                remotes.error_message.unwrap_or_default(),
                None,
                snapshot,
            )
        }
    }

    fn mutation_failure(
        &self,
        repository: &GitRepositorySnapshot,
        result: &GitCommandResult,
    ) -> GitRemoteOperationResult {
        let remotes = self.read_remotes(repository, &NoCancellation);
        let status = self.status_service.read(repository, &NoCancellation);
        let snapshot: Option<GitStatusSnapshot> = if status.is_success {
            status.snapshot
        } else {
            None
        };
        GitRemoteOperationResult::failure(
            result.failure_kind.normalized(),
            result.error_message.clone(),
            if remotes.is_success {
                remotes.remotes
            } else {
                None
            },
            snapshot,
        )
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

fn working_root(repository: &GitRepositorySnapshot) -> Option<&str> {
    if repository.kind == GitRepositoryKind::WorkingTree {
        repository
            .repository_root
            .as_deref()
            .filter(|root| !root.trim().is_empty())
    } else {
        None
    }
}

fn remote_invalid(message: impl Into<String>) -> GitRemoteOperationResult {
    GitRemoteOperationResult::failure(GitOperationFailureKind::InvalidRequest, message, None, None)
}

fn validate_remote_request(
    repository: &GitRepositorySnapshot,
    name: Option<&str>,
    url: Option<&str>,
    allow_empty_name: bool,
) -> Option<String> {
    if working_root(repository).is_none() {
        return Some("远端操作只适用于具有工作区的 Git 仓库。".to_owned());
    }
    if !allow_empty_name || name.is_some_and(|value| !value.trim().is_empty()) {
        if let Some(error) = validate_name(name, "remote 名称") {
            return Some(error);
        }
    }
    if let Some(url) = url {
        if url.trim().is_empty() || url.starts_with('-') {
            return Some("remote 地址无效。".to_owned());
        }
    }
    None
}

fn validate_name(value: Option<&str>, display_name: &str) -> Option<String> {
    let Some(value) = value else {
        return Some(format!("{display_name}无效。"));
    };
    if value.trim().is_empty()
        || value.starts_with('-')
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Some(format!("{display_name}无效。"));
    }
    None
}

fn validate_push_reference(reference: Option<&str>, display_name: &str) -> Option<String> {
    let Some(reference) = reference else {
        return Some(format!("{display_name}无效。"));
    };
    if reference.trim().is_empty()
        || (!reference.starts_with("refs/heads/") && !reference.starts_with("refs/tags/"))
        || reference.starts_with('-')
        || reference
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Some(format!("{display_name}无效。"));
    }
    None
}

fn normalize_push_reference(reference: &str) -> String {
    let normalized = reference.trim();
    if normalized.starts_with("refs/") {
        normalized.to_owned()
    } else {
        format!("refs/heads/{normalized}")
    }
}

fn short_reference(reference: &str) -> String {
    if let Some(name) = reference.strip_prefix("refs/heads/") {
        name.to_owned()
    } else if let Some(name) = reference.strip_prefix("refs/tags/") {
        name.to_owned()
    } else {
        reference.to_owned()
    }
}

struct RemoteBuilder {
    fetch_url: Option<String>,
    push_url: Option<String>,
}

/// 解析 `git remote -v`；每个 remote 必须同时具备 fetch 与 push 地址。
pub fn parse_remotes(output: &str) -> Option<Vec<GitRemoteInfo>> {
    let mut builders: HashMap<String, RemoteBuilder> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    for raw_line in output.split('\n').filter(|line| !line.is_empty()) {
        let line = raw_line.trim_end_matches('\r');
        let Some((name, remainder)) = line.split_once('\t') else {
            return None;
        };
        if name.is_empty() {
            return None;
        }
        let (is_fetch, is_push, suffix_len) = if remainder.ends_with(" (fetch)") {
            (true, false, " (fetch)".len())
        } else if remainder.ends_with(" (push)") {
            (false, true, " (push)".len())
        } else {
            return None;
        };
        let _ = is_push;
        let url = &remainder[..remainder.len() - suffix_len];
        if !builders.contains_key(name) {
            names.push(name.to_owned());
        }
        let builder = builders.entry(name.to_owned()).or_insert(RemoteBuilder {
            fetch_url: None,
            push_url: None,
        });
        if is_fetch {
            builder.fetch_url = Some(url.to_owned());
        } else {
            builder.push_url = Some(url.to_owned());
        }
    }
    let mut remotes = Vec::new();
    for name in names {
        let builder = builders.remove(&name)?;
        remotes.push(GitRemoteInfo {
            name,
            fetch_url: builder.fetch_url?,
            push_url: builder.push_url?,
        });
    }
    remotes.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Some(remotes)
}
