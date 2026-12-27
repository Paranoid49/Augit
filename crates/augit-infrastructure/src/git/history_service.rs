//! 提交历史分页与筛选、哈希/范围、作者、提交详情、Blame、文件历史与版本比较。

use std::collections::{HashMap, HashSet};

use augit_core::git::{
    GitAuthorInfo, GitAuthorsResult, GitBlameLine, GitBlameResult, GitChangeKind,
    GitCommitChangedFile, GitCommitDetails, GitCommitDetailsResult, GitComparisonDocument,
    GitComparisonRequest, GitComparisonResult, GitDiffContentStatus, GitHistoryEntry,
    GitHistoryFilter, GitHistoryPage, GitHistoryRequest, GitHistoryResult, GitOperationFailureKind,
    GitReferenceInfo, GitReferenceKind, GitRepositoryKind, GitRepositorySnapshot, GitRuntimeInfo,
    GitUnpushedResult,
};
use chrono::{DateTime, FixedOffset, SecondsFormat, TimeZone, Utc};

use super::cancel::GitCancellation;
use super::command_result::{GitCommandMode, GitCommandResult};
use super::command_runner::GitCommandRunner;
use super::diff_service::{is_binary_patch, EMPTY_TREE_HASH};
use super::paths::normalize_relative_path;

const RECORD_SEPARATOR: char = '\x1e';
const FIELD_SEPARATOR: char = '\x1f';
const HISTORY_FORMAT: &str = "\x1e%H\x1f%h\x1f%P\x1f%an\x1f%ae\x1f%cn\x1f%ce\x1f%aI\x1f%s\x1f%D";
const MAXIMUM_HISTORY_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const MAXIMUM_DETAILS_OUTPUT_BYTES: usize = 20 * 1024 * 1024;
const MAXIMUM_HASH_MATCHES: usize = 500;
const MAXIMUM_SIDE_BYTES: i64 = 10 * 1024 * 1024;
const FULL_FILE_CONTEXT_ARGUMENT: &str = "--unified=10485760";

#[derive(Debug, Clone)]
pub struct GitHistoryService {
    runtime: GitRuntimeInfo,
    query_runner: GitCommandRunner,
    details_runner: GitCommandRunner,
}

impl GitHistoryService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        let query_runner = GitCommandRunner::with_limits(
            std::time::Duration::from_secs(30),
            MAXIMUM_HISTORY_OUTPUT_BYTES,
        );
        let details_runner = GitCommandRunner::with_limits(
            std::time::Duration::from_secs(30),
            MAXIMUM_DETAILS_OUTPUT_BYTES,
        );
        Self::with_runners(runtime, query_runner, details_runner)
    }

    pub fn with_runners(
        runtime: GitRuntimeInfo,
        query_runner: GitCommandRunner,
        details_runner: GitCommandRunner,
    ) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self {
            runtime,
            query_runner,
            details_runner,
        })
    }

    /// 读取所有分支与远端引用历史中出现过的作者，按姓名、邮箱忽略大小写排序去重。
    pub fn read_authors<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        cancel: &C,
    ) -> GitAuthorsResult {
        let Some(root) = history_root(repository) else {
            return GitAuthorsResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史只适用于具有工作区的 Git 仓库。",
            );
        };
        let format = format!("--format=%an{FIELD_SEPARATOR}%ae");
        let result = self.run_query(
            root,
            &[
                "-c",
                "core.quotePath=false",
                "log",
                "--branches",
                "--remotes",
                &format,
            ],
            cancel,
        );
        if !result.is_success() {
            return GitAuthorsResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        let mut by_key: HashMap<String, GitAuthorInfo> = HashMap::new();
        for raw_line in result
            .standard_output
            .split('\n')
            .filter(|line| !line.is_empty())
        {
            let line = raw_line.trim_end_matches('\r');
            let fields: Vec<&str> = line.split(FIELD_SEPARATOR).collect();
            if fields.len() != 2 {
                continue;
            }
            let name = fields[0].trim().to_owned();
            let email = fields[1].trim().to_owned();
            if name.is_empty() && email.is_empty() {
                continue;
            }
            let key = format!("{}\0{}", name.to_lowercase(), email.to_lowercase());
            by_key.entry(key).or_insert(GitAuthorInfo { name, email });
        }
        let mut authors: Vec<GitAuthorInfo> = by_key.into_values().collect();
        authors.sort_by(|left, right| {
            left.name
                .to_lowercase()
                .cmp(&right.name.to_lowercase())
                .then_with(|| left.email.to_lowercase().cmp(&right.email.to_lowercase()))
        });
        GitAuthorsResult::success(authors)
    }

    pub fn read_page<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        request: &GitHistoryRequest,
        cancel: &C,
    ) -> GitHistoryResult {
        let Some(root) = history_root(repository) else {
            return GitHistoryResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史只适用于具有工作区的 Git 仓库。",
            );
        };
        if request.page < 0 || !(1..=500).contains(&request.page_size) {
            return GitHistoryResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史页码必须大于或等于零，每页数量必须在 1 到 500 之间。",
            );
        }
        let default_filter = GitHistoryFilter::default();
        let filter = request.filter.as_ref().unwrap_or(&default_filter);
        let requested_paths: Vec<&str> = match filter.paths.as_ref() {
            Some(paths) if !paths.is_empty() => paths.iter().map(String::as_str).collect(),
            _ => match filter.file_path.as_deref() {
                Some(path) if !path.trim().is_empty() => vec![path],
                _ => Vec::new(),
            },
        };
        let mut normalized_paths: Vec<String> = Vec::new();
        for requested_path in requested_paths {
            if requested_path.trim().is_empty() {
                continue;
            }
            let Some((normalized, _)) = normalize_relative_path(root, requested_path) else {
                return GitHistoryResult::failure(
                    GitOperationFailureKind::InvalidRequest,
                    "历史筛选的文件路径越过了仓库边界。",
                );
            };
            if !normalized_paths.contains(&normalized) {
                normalized_paths.push(normalized);
            }
        }

        let hash_prefixes = parse_hash_prefixes(filter.hash.as_deref());
        let hash_revisions = if hash_prefixes.is_empty() {
            Vec::new()
        } else {
            self.expand_hash_prefixes(root, &hash_prefixes, cancel)
        };
        let hash_mode = !hash_revisions.is_empty();
        let mut arguments: Vec<String>;
        if hash_mode {
            arguments = vec![
                "log".to_owned(),
                "--no-walk=unsorted".to_owned(),
                "--ignore-missing".to_owned(),
                "--decorate=full".to_owned(),
                format!("--format={HISTORY_FORMAT}"),
            ];
            arguments.extend(hash_revisions);
        } else {
            let mut starting_revisions: Vec<String> = Vec::new();
            let has_range = filter
                .range_exclusive
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
                || filter
                    .range_inclusive
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty());
            if has_range {
                let exclusive = filter
                    .range_exclusive
                    .as_deref()
                    .filter(|value| !value.trim().is_empty());
                let inclusive = filter
                    .range_inclusive
                    .as_deref()
                    .filter(|value| !value.trim().is_empty());
                let (Some(exclusive), Some(inclusive)) = (exclusive, inclusive) else {
                    return GitHistoryResult::failure(
                        GitOperationFailureKind::InvalidRequest,
                        "范围筛选需要同时给出两端引用。",
                    );
                };
                let exclusive_revision = self.resolve_revision(root, exclusive, cancel);
                let inclusive_revision = self.resolve_revision(root, inclusive, cancel);
                let (Some(exclusive_revision), Some(inclusive_revision)) =
                    (exclusive_revision, inclusive_revision)
                else {
                    return empty_page(request);
                };
                starting_revisions.push(format!("{exclusive_revision}..{inclusive_revision}"));
            } else {
                let branch_names: Vec<&str> = match filter.branches.as_ref() {
                    Some(branches) if !branches.is_empty() => {
                        branches.iter().map(String::as_str).collect()
                    }
                    _ => match filter.branch.as_deref() {
                        Some(branch) if !branch.trim().is_empty() => vec![branch],
                        _ => Vec::new(),
                    },
                };
                for branch_name in &branch_names {
                    if let Some(resolved) = self.resolve_revision(root, branch_name, cancel) {
                        starting_revisions.push(resolved);
                    }
                }
                if !branch_names.is_empty() && starting_revisions.is_empty() {
                    return empty_page(request);
                }
            }
            let skip = i64::from(request.page) * i64::from(request.page_size);
            let max_count = request.page_size + 1;
            arguments = vec![
                "log".to_owned(),
                "--topo-order".to_owned(),
                "--decorate=full".to_owned(),
                format!("--max-count={max_count}"),
                format!("--skip={skip}"),
                format!("--format={HISTORY_FORMAT}"),
            ];
            if let Some(message) = filter
                .message
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                arguments.push("--fixed-strings".to_owned());
                arguments.push("--regexp-ignore-case".to_owned());
                arguments.push(format!("--grep={message}"));
            }
            let authors: Vec<&str> = match filter.authors.as_ref() {
                Some(authors) if !authors.is_empty() => {
                    authors.iter().map(String::as_str).collect()
                }
                _ => match filter.author.as_deref() {
                    Some(author) if !author.trim().is_empty() => vec![author],
                    _ => Vec::new(),
                },
            };
            if !authors.is_empty() {
                arguments.push("--regexp-ignore-case".to_owned());
                for author in authors {
                    arguments.push(format!("--author={}", regex::escape(author)));
                }
            }
            if let Some(since) = filter
                .since
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                arguments.push(format!("--since={since}"));
            }
            if let Some(until) = filter
                .until
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                arguments.push(format!("--until={until}"));
            }
            if starting_revisions.is_empty() {
                arguments.push("--all".to_owned());
            } else {
                arguments.extend(starting_revisions);
            }
            if !normalized_paths.is_empty() {
                arguments.push("--".to_owned());
                arguments.extend(normalized_paths);
            }
        }

        let result = self.run_query(root, &arguments, cancel);
        if !result.is_success() {
            return GitHistoryResult::failure(
                result.failure_kind.normalized(),
                result.error_message,
            );
        }
        if result.is_output_truncated {
            return GitHistoryResult::failure(
                GitOperationFailureKind::CommandFailed,
                "当前历史页输出超过 8 MB，请缩小每页数量或增加筛选条件。",
            );
        }
        let Some(mut parsed) = parse_history(&result.standard_output) else {
            return GitHistoryResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析 Git 提交历史。",
            );
        };
        let page = if hash_mode {
            parsed.sort_by(|left, right| {
                let left_date = parse_date(&left.author_date).map(|d| d.timestamp_millis());
                let right_date = parse_date(&right.author_date).map(|d| d.timestamp_millis());
                right_date.cmp(&left_date)
            });
            parsed.truncate(MAXIMUM_HASH_MATCHES);
            let skip = (i64::from(request.page) * i64::from(request.page_size)).max(0) as usize;
            let has_next = parsed.len() > skip.saturating_add(request.page_size as usize);
            let entries: Vec<GitHistoryEntry> = parsed
                .into_iter()
                .skip(skip)
                .take(request.page_size as usize)
                .collect();
            GitHistoryPage {
                page: request.page,
                page_size: request.page_size,
                has_previous_page: request.page > 0,
                has_next_page: has_next,
                entries,
            }
        } else {
            let has_next = parsed.len() > request.page_size as usize;
            let entries: Vec<GitHistoryEntry> = parsed
                .into_iter()
                .take(request.page_size as usize)
                .collect();
            GitHistoryPage {
                page: request.page,
                page_size: request.page_size,
                has_previous_page: request.page > 0,
                has_next_page: has_next,
                entries,
            }
        };
        GitHistoryResult::success(page)
    }

    /// 读取本地上游尚未包含的提交；没有上游时以可读原因失败。
    pub fn read_unpushed<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        maximum: i32,
        cancel: &C,
    ) -> GitUnpushedResult {
        let Some(root) = history_root(repository) else {
            return GitUnpushedResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史只适用于具有工作区的 Git 仓库。",
            );
        };
        let upstream_result = self.run_query(
            root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            cancel,
        );
        let upstream_name = if upstream_result.is_success() {
            upstream_result.standard_output.trim().to_owned()
        } else {
            String::new()
        };
        if upstream_name.is_empty() {
            return GitUnpushedResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "当前分支没有配置上游，无法生成推送预览。",
            );
        }
        let max_count = maximum.clamp(1, 500);
        let arguments = vec![
            "log".to_owned(),
            "--topo-order".to_owned(),
            format!("--max-count={max_count}"),
            format!("--format={HISTORY_FORMAT}"),
            "@{u}..HEAD".to_owned(),
        ];
        let result = self.run_query(root, &arguments, cancel);
        if !result.is_success() {
            let message = if result.error_message.is_empty() {
                "无法读取待推送提交。".to_owned()
            } else {
                result.error_message
            };
            return GitUnpushedResult::failure(GitOperationFailureKind::CommandFailed, message);
        }
        let Some(parsed) = parse_history(&result.standard_output) else {
            return GitUnpushedResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析待推送提交。",
            );
        };
        GitUnpushedResult::success(parsed, upstream_name)
    }

    pub fn read_commit<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        revision: &str,
        cancel: &C,
    ) -> GitCommitDetailsResult {
        let Some(root) = history_root(repository) else {
            return GitCommitDetailsResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史只适用于具有工作区的 Git 仓库。",
            );
        };
        let Some(resolved) = self.resolve_revision(root, revision, cancel) else {
            return GitCommitDetailsResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "指定提交不存在或不是唯一提交。",
            );
        };
        let metadata_result = self.run_details(
            root,
            &[
                "-c",
                "core.quotePath=false",
                "show",
                "-s",
                "--decorate=full",
                "--date=iso-strict",
                "--format=%H%x00%h%x00%P%x00%an%x00%ae%x00%cn%x00%ce%x00%aI%x00%s%x00%D%x00%B",
                &resolved,
            ],
            cancel,
        );
        if !metadata_result.is_success() {
            return GitCommitDetailsResult::failure(
                metadata_result.failure_kind.normalized(),
                metadata_result.error_message,
            );
        }
        if metadata_result.is_output_truncated {
            return GitCommitDetailsResult::failure(
                GitOperationFailureKind::CommandFailed,
                "提交信息超过 20 MB，已停止读取。",
            );
        }
        let Some((entry, body)) = parse_commit_metadata(&metadata_result.standard_output) else {
            return GitCommitDetailsResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析提交元数据。",
            );
        };
        let files_result = self.run_details(
            root,
            &[
                "diff-tree",
                "--root",
                "--no-commit-id",
                "--name-status",
                "-r",
                "-z",
                "-M",
                &resolved,
            ],
            cancel,
        );
        if !files_result.is_success() {
            return GitCommitDetailsResult::failure(
                files_result.failure_kind.normalized(),
                files_result.error_message,
            );
        }
        if files_result.is_output_truncated {
            return GitCommitDetailsResult::failure(
                GitOperationFailureKind::CommandFailed,
                "提交变化文件列表超过 20 MB，已停止读取。",
            );
        }
        let Some(files) = parse_changed_files(&files_result.standard_output) else {
            return GitCommitDetailsResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析提交变化文件列表。",
            );
        };
        GitCommitDetailsResult::success(GitCommitDetails {
            commit: entry,
            body,
            files,
        })
    }

    pub fn read_blame<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        relative_path: &str,
        revision: Option<&str>,
        cancel: &C,
    ) -> GitBlameResult {
        let Some(root) = history_root(repository) else {
            return GitBlameResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史只适用于具有工作区的 Git 仓库。",
            );
        };
        let Some((normalized_path, _)) = normalize_relative_path(root, relative_path) else {
            return GitBlameResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "Blame 文件路径越过了仓库边界。",
            );
        };
        let mut arguments: Vec<String> = vec![
            "-c".to_owned(),
            "core.quotePath=false".to_owned(),
            "blame".to_owned(),
            "--root".to_owned(),
            "--line-porcelain".to_owned(),
        ];
        if let Some(revision) = revision.filter(|value| !value.trim().is_empty()) {
            let Some(resolved) = self.resolve_revision(root, revision, cancel) else {
                return GitBlameResult::failure(
                    GitOperationFailureKind::InvalidRequest,
                    "指定 Blame 引用不存在或不是唯一提交。",
                );
            };
            arguments.push(resolved);
        }
        arguments.push("--".to_owned());
        arguments.push(normalized_path);
        let result = self.run_details(root, &arguments, cancel);
        if !result.is_success() {
            return GitBlameResult::failure(result.failure_kind.normalized(), result.error_message);
        }
        if result.is_output_truncated {
            return GitBlameResult::failure(
                GitOperationFailureKind::CommandFailed,
                "Blame 输出超过 20 MB，已停止读取。",
            );
        }
        let Some(lines) = parse_blame(&result.standard_output) else {
            return GitBlameResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法解析 Git blame 输出。",
            );
        };
        GitBlameResult::success(lines)
    }

    pub fn read_commit_file_diff<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        revision: &str,
        relative_path: &str,
        ignore_whitespace: bool,
        cancel: &C,
    ) -> GitComparisonResult {
        let Some(root) = history_root(repository) else {
            return GitComparisonResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史只适用于具有工作区的 Git 仓库。",
            );
        };
        let Some(resolved) = self.resolve_revision(root, revision, cancel) else {
            return GitComparisonResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "指定提交不存在或不是唯一提交。",
            );
        };
        let Some((normalized_path, _)) = normalize_relative_path(root, relative_path) else {
            return GitComparisonResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "提交 diff 文件路径越过了仓库边界。",
            );
        };
        let parent_revision = format!("{resolved}^");
        let old_size = self
            .read_blob_size(root, &parent_revision, &normalized_path, cancel)
            .unwrap_or(0);
        let new_size = self
            .read_blob_size(root, &resolved, &normalized_path, cancel)
            .unwrap_or(0);
        if old_size > MAXIMUM_SIDE_BYTES || new_size > MAXIMUM_SIDE_BYTES {
            return GitComparisonResult::success(GitComparisonDocument {
                status: GitDiffContentStatus::SideTooLarge,
                base_revision: format!("{revision}^"),
                target_revision: Some(revision.to_owned()),
                relative_path: Some(normalized_path),
                unified_patch: None,
            });
        }
        let mut arguments: Vec<String> = vec![
            "-c".to_owned(),
            "core.quotePath=false".to_owned(),
            "show".to_owned(),
            "--format=".to_owned(),
            "--root".to_owned(),
            "--diff-merges=first-parent".to_owned(),
            "--no-ext-diff".to_owned(),
            "--no-textconv".to_owned(),
            "--find-renames=50%".to_owned(),
            "--full-index".to_owned(),
            FULL_FILE_CONTEXT_ARGUMENT.to_owned(),
        ];
        if ignore_whitespace {
            arguments.push("--ignore-all-space".to_owned());
        }
        arguments.push(resolved.clone());
        arguments.push("--".to_owned());
        arguments.push(normalized_path.clone());
        let result = self.run_details(root, &arguments, cancel);
        if !result.is_success() {
            return GitComparisonResult::failure(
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
        GitComparisonResult::success(GitComparisonDocument {
            status,
            base_revision: format!("{revision}^"),
            target_revision: Some(revision.to_owned()),
            relative_path: Some(normalized_path),
            unified_patch: if status == GitDiffContentStatus::Ready {
                Some(result.standard_output)
            } else {
                None
            },
        })
    }

    pub fn compare<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        request: &GitComparisonRequest,
        cancel: &C,
    ) -> GitComparisonResult {
        let Some(root) = history_root(repository) else {
            return GitComparisonResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "历史只适用于具有工作区的 Git 仓库。",
            );
        };
        let Some(base_revision) = self.resolve_revision(root, &request.base_revision, cancel)
        else {
            return GitComparisonResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "比较的基准引用不存在或不是唯一提交。",
            );
        };
        let mut target_revision = None;
        if let Some(target) = request
            .target_revision
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            let Some(resolved) = self.resolve_revision(root, target, cancel) else {
                return GitComparisonResult::failure(
                    GitOperationFailureKind::InvalidRequest,
                    "比较的目标引用不存在或不是唯一提交。",
                );
            };
            target_revision = Some(resolved);
        }
        let mut normalized_path = None;
        let mut full_path = None;
        if let Some(relative_path) = request
            .relative_path
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            let Some((normalized, full)) = normalize_relative_path(root, relative_path) else {
                return GitComparisonResult::failure(
                    GitOperationFailureKind::InvalidRequest,
                    "比较文件路径越过了仓库边界。",
                );
            };
            normalized_path = Some(normalized);
            full_path = Some(full);
        }
        if let Some(path) = normalized_path.as_deref() {
            let base_size = self
                .read_blob_size(root, &base_revision, path, cancel)
                .unwrap_or(0);
            let target_size = if let Some(target) = target_revision.as_deref() {
                self.read_blob_size(root, target, path, cancel).unwrap_or(0)
            } else {
                full_path
                    .as_deref()
                    .and_then(|full| std::fs::metadata(full).ok())
                    .map(|metadata| metadata.len() as i64)
                    .unwrap_or(0)
            };
            if base_size > MAXIMUM_SIDE_BYTES || target_size > MAXIMUM_SIDE_BYTES {
                return GitComparisonResult::success(GitComparisonDocument {
                    status: GitDiffContentStatus::SideTooLarge,
                    base_revision: request.base_revision.clone(),
                    target_revision: request.target_revision.clone(),
                    relative_path: normalized_path,
                    unified_patch: None,
                });
            }
        }
        let mut arguments: Vec<String> = vec![
            "-c".to_owned(),
            "core.quotePath=false".to_owned(),
            "diff".to_owned(),
            "--no-ext-diff".to_owned(),
            "--no-textconv".to_owned(),
            "--find-renames=50%".to_owned(),
            "--full-index".to_owned(),
            FULL_FILE_CONTEXT_ARGUMENT.to_owned(),
        ];
        if request.ignore_whitespace {
            arguments.push("--ignore-all-space".to_owned());
        }
        arguments.push(base_revision);
        if let Some(target) = target_revision.as_ref() {
            arguments.push(target.clone());
        }
        if let Some(path) = normalized_path.as_ref() {
            arguments.push("--".to_owned());
            arguments.push(path.clone());
        }
        let result = self.run_details(root, &arguments, cancel);
        if !result.is_success() {
            return GitComparisonResult::failure(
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
        GitComparisonResult::success(GitComparisonDocument {
            status,
            base_revision: request.base_revision.clone(),
            target_revision: request.target_revision.clone(),
            relative_path: normalized_path,
            unified_patch: if status == GitDiffContentStatus::Ready {
                Some(result.standard_output)
            } else {
                None
            },
        })
    }

    /// 解析提交的父版本；首个提交回退为空树对象。
    pub fn resolve_parent_revision<C: GitCancellation + ?Sized>(
        &self,
        repository_root: &str,
        commit: &str,
        cancel: &C,
    ) -> Option<String> {
        let hash = self.resolve_revision(repository_root, commit, cancel)?;
        let parent_value = format!("{hash}^");
        let parent = self.run_query(
            repository_root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &parent_value,
            ],
            cancel,
        );
        if parent.is_success() && !parent.standard_output.trim().is_empty() {
            Some(parent.standard_output.trim().to_owned())
        } else {
            Some(EMPTY_TREE_HASH.to_owned())
        }
    }

    fn expand_hash_prefixes<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        prefixes: &[String],
        cancel: &C,
    ) -> Vec<String> {
        let mut arguments: Vec<String> = vec!["rev-parse".to_owned()];
        for prefix in prefixes {
            arguments.push(format!("--disambiguate={prefix}"));
        }
        let result = self.run_query(root, &arguments, cancel);
        if !result.is_success() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        result
            .standard_output
            .split('\n')
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .filter(|line| seen.insert((*line).to_owned()))
            .map(ToOwned::to_owned)
            .collect()
    }

    fn resolve_revision<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        revision: &str,
        cancel: &C,
    ) -> Option<String> {
        if revision.trim().is_empty() || revision.starts_with('-') {
            return None;
        }
        let value = format!("{revision}^{{commit}}");
        let result = self.run_query(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &value,
            ],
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

    fn read_blob_size<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        revision: &str,
        relative_path: &str,
        cancel: &C,
    ) -> Option<i64> {
        let object = format!("{revision}:{relative_path}");
        let result = self.run_query(root, &["cat-file", "-s", &object], cancel);
        if result.is_success() {
            result.standard_output.trim().parse::<i64>().ok()
        } else {
            None
        }
    }

    fn run_query<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        cancel: &C,
    ) -> GitCommandResult {
        self.query_runner.run(
            self.runtime.executable().expect("构造时已校验"),
            root,
            arguments,
            GitCommandMode::LocalQuery,
            cancel,
        )
    }

    fn run_details<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        arguments: &[impl AsRef<std::ffi::OsStr>],
        cancel: &C,
    ) -> GitCommandResult {
        self.details_runner.run(
            self.runtime.executable().expect("构造时已校验"),
            root,
            arguments,
            GitCommandMode::LocalQuery,
            cancel,
        )
    }
}

fn history_root(repository: &GitRepositorySnapshot) -> Option<&str> {
    if repository.kind == GitRepositoryKind::WorkingTree {
        repository
            .repository_root
            .as_deref()
            .filter(|root| !root.trim().is_empty())
    } else {
        None
    }
}

fn empty_page(request: &GitHistoryRequest) -> GitHistoryResult {
    GitHistoryResult::success(GitHistoryPage {
        page: request.page,
        page_size: request.page_size,
        has_previous_page: request.page > 0,
        has_next_page: false,
        entries: Vec::new(),
    })
}

fn parse_hash_prefixes(hash: Option<&str>) -> Vec<String> {
    let Some(hash) = hash.filter(|value| !value.trim().is_empty()) else {
        return Vec::new();
    };
    let words: Vec<String> = hash
        .split([' ', '\t', '\r', '\n', ',', ';'])
        .map(str::trim)
        .filter(|word| !word.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    for word in &words {
        if !(7..=64).contains(&word.len()) || !word.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Vec::new();
        }
    }
    words
}

fn parse_date(value: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value.trim()).ok()
}

/// 解析历史日志（`--decorate=full`）的 10 字段记录。
pub fn parse_history(output: &str) -> Option<Vec<GitHistoryEntry>> {
    let mut parsed = Vec::new();
    for raw_line in output.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        let Some(record_index) = line.find(RECORD_SEPARATOR) else {
            continue;
        };
        let graph = line[..record_index].trim_end().to_owned();
        let fields: Vec<&str> = line[record_index + RECORD_SEPARATOR.len_utf8()..]
            .split(FIELD_SEPARATOR)
            .collect();
        if fields.len() != 10 || parse_date(fields[7]).is_none() {
            return None;
        }
        parsed.push(GitHistoryEntry {
            graph,
            full_hash: fields[0].to_owned(),
            short_hash: fields[1].to_owned(),
            parent_hashes: fields[2]
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect(),
            author_name: fields[3].to_owned(),
            author_email: fields[4].to_owned(),
            committer_name: fields[5].to_owned(),
            committer_email: fields[6].to_owned(),
            author_date: fields[7].to_owned(),
            subject: fields[8].to_owned(),
            references: parse_references(fields[9]),
        });
    }
    Some(parsed)
}

fn parse_commit_metadata(output: &str) -> Option<(GitHistoryEntry, String)> {
    let fields: Vec<&str> = output.splitn(11, '\0').collect();
    if fields.len() != 11 || parse_date(fields[7]).is_none() {
        return None;
    }
    let entry = GitHistoryEntry {
        graph: "*".to_owned(),
        full_hash: fields[0].to_owned(),
        short_hash: fields[1].to_owned(),
        parent_hashes: fields[2]
            .split_whitespace()
            .map(ToOwned::to_owned)
            .collect(),
        author_name: fields[3].to_owned(),
        author_email: fields[4].to_owned(),
        committer_name: fields[5].to_owned(),
        committer_email: fields[6].to_owned(),
        author_date: fields[7].to_owned(),
        subject: fields[8].to_owned(),
        references: parse_references(fields[9]),
    };
    let body = fields[10].trim_end_matches(['\r', '\n']).to_owned();
    Some((entry, body))
}

fn parse_references(decorations: &str) -> Vec<GitReferenceInfo> {
    if decorations.trim().is_empty() {
        return Vec::new();
    }
    let mut references = Vec::new();
    for raw in decorations
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let mut value = raw;
        let is_head = value.starts_with("HEAD -> ");
        if is_head {
            value = &value["HEAD -> ".len()..];
        }
        if let Some(stripped) = value.strip_prefix("tag: ") {
            value = stripped;
        }
        let (kind, name) = if let Some(name) = value.strip_prefix("refs/heads/") {
            (GitReferenceKind::LocalBranch, name)
        } else if let Some(name) = value.strip_prefix("refs/remotes/") {
            (GitReferenceKind::RemoteBranch, name)
        } else if let Some(name) = value.strip_prefix("refs/tags/") {
            (GitReferenceKind::Tag, name)
        } else {
            (GitReferenceKind::Other, value)
        };
        references.push(GitReferenceInfo {
            kind,
            name: name.to_owned(),
            is_head,
        });
    }
    references
}

fn map_change_kind(status: char) -> GitChangeKind {
    match status {
        'A' => GitChangeKind::Added,
        'D' => GitChangeKind::Deleted,
        'R' => GitChangeKind::Renamed,
        'C' => GitChangeKind::Copied,
        'T' => GitChangeKind::TypeChanged,
        'U' => GitChangeKind::Unmerged,
        _ => GitChangeKind::Modified,
    }
}

/// 解析 `diff-tree --name-status -r -z -M` 输出。
pub fn parse_changed_files(output: &str) -> Option<Vec<GitCommitChangedFile>> {
    let fields: Vec<&str> = output
        .split('\0')
        .filter(|field| !field.is_empty())
        .collect();
    let mut parsed = Vec::new();
    let mut index = 0usize;
    while index < fields.len() {
        let status = fields[index];
        index += 1;
        if status.is_empty() || index >= fields.len() {
            return None;
        }
        let code = status.chars().next()?;
        if matches!(code, 'R' | 'C') {
            let original = fields[index].replace('\\', "/");
            index += 1;
            if index >= fields.len() {
                return None;
            }
            let relative = fields[index].replace('\\', "/");
            index += 1;
            parsed.push(GitCommitChangedFile {
                kind: map_change_kind(code),
                relative_path: relative,
                original_relative_path: Some(original),
            });
        } else {
            let relative = fields[index].replace('\\', "/");
            index += 1;
            parsed.push(GitCommitChangedFile {
                kind: map_change_kind(code),
                relative_path: relative,
                original_relative_path: None,
            });
        }
    }
    Some(parsed)
}

/// 解析 `git blame --root --line-porcelain` 输出。
pub fn parse_blame(output: &str) -> Option<Vec<GitBlameLine>> {
    let normalized = output.replace("\r\n", "\n");
    let raw_lines: Vec<&str> = normalized.split('\n').collect();
    let mut parsed = Vec::new();
    let mut index = 0usize;
    while index < raw_lines.len() {
        let header: Vec<&str> = raw_lines[index].split_whitespace().collect();
        let line_number = if header.len() >= 3 && header[0].len() == 40 {
            header[2].parse::<i32>().ok()
        } else {
            None
        };
        let Some(line_number) = line_number else {
            if raw_lines[index].is_empty() {
                index += 1;
                continue;
            }
            return None;
        };
        let hash = header[0].to_owned();
        let mut author = String::new();
        let mut email = String::new();
        let mut author_time = 0i64;
        let mut committer_time: Option<i64> = None;
        let mut offset_seconds = 0i32;
        let mut summary = String::new();
        let mut file_path = String::new();
        let mut previous_revision = String::new();
        let mut content: Option<String> = None;
        index += 1;
        while index < raw_lines.len() {
            let line = raw_lines[index];
            index += 1;
            if let Some(stripped) = line.strip_prefix('\t') {
                content = Some(stripped.to_owned());
                break;
            }
            let (key, value) = match line.split_once(' ') {
                Some((key, value)) => (key, value),
                None => (line, ""),
            };
            match key {
                "author" => author = value.to_owned(),
                "author-mail" => email = value.trim_matches(['<', '>']).to_owned(),
                "author-time" => author_time = value.parse::<i64>().unwrap_or(0),
                "author-tz" => offset_seconds = parse_git_offset(value),
                "committer-time" => {
                    if let Ok(committed) = value.parse::<i64>() {
                        committer_time = Some(committed);
                    }
                }
                "summary" => summary = value.to_owned(),
                "filename" => file_path = value.replace('\\', "/"),
                "previous" => {
                    previous_revision = value
                        .split_once(' ')
                        .map_or(value, |(hash, _)| hash)
                        .to_owned();
                }
                _ => {}
            }
        }
        let content = content?;
        let offset = FixedOffset::east_opt(offset_seconds)
            .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
        let author_date = timestamp_to_string(author_time, offset);
        let committer_date = committer_time.map(|seconds| {
            timestamp_to_string(
                seconds,
                FixedOffset::east_opt(0).expect("UTC 偏移常量必须合法"),
            )
        });
        parsed.push(GitBlameLine {
            line_number,
            commit_hash: hash,
            author_name: author,
            author_email: email,
            author_date,
            summary,
            relative_path: file_path,
            content,
            previous_revision,
            committer_date,
        });
    }
    Some(parsed)
}

fn parse_git_offset(value: &str) -> i32 {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || !matches!(bytes[0], b'+' | b'-') {
        return 0;
    }
    let Some(hours) = value[1..3].parse::<i32>().ok() else {
        return 0;
    };
    let Some(minutes) = value[3..5].parse::<i32>().ok() else {
        return 0;
    };
    let magnitude = hours * 3600 + minutes * 60;
    if bytes[0] == b'-' {
        -magnitude
    } else {
        magnitude
    }
}

fn timestamp_to_string(seconds: i64, offset: FixedOffset) -> String {
    let utc = Utc
        .timestamp_opt(seconds, 0)
        .single()
        .unwrap_or_else(|| Utc.timestamp_opt(0, 0).single().expect("Unix 纪元必须合法"));
    utc.with_timezone(&offset)
        .to_rfc3339_opts(SecondsFormat::AutoSi, false)
}
