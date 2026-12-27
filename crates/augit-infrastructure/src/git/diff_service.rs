//! 工作区 / 版本差异：HEAD↔磁盘（含暂存与后续工作区变化）、两侧大小限制与二进制摘要。

use std::fs;
use std::path::Path;

use augit_core::git::{
    GitChangeKind, GitChangedFile, GitDiffContentStatus, GitDiffDocument, GitDiffOptions,
    GitDiffResult, GitLineEndings, GitOperationFailureKind, GitRepositoryKind,
    GitRepositorySnapshot, GitRuntimeInfo,
};

use super::cancel::GitCancellation;
use super::command_result::{GitCommandMode, GitCommandResult};
use super::command_runner::GitCommandRunner;
use super::paths::normalize_relative_path;

const MAXIMUM_SIDE_BYTES: i64 = 10 * 1024 * 1024;
const MAXIMUM_DIFF_BYTES: usize = 20 * 1024 * 1024;
const FULL_FILE_CONTEXT_ARGUMENT: &str = "--unified=10485760";
pub const EMPTY_TREE_HASH: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, Clone)]
pub struct GitDiffService {
    runtime: GitRuntimeInfo,
    query_runner: GitCommandRunner,
    diff_runner: GitCommandRunner,
}

impl GitDiffService {
    pub fn new(runtime: GitRuntimeInfo) -> Result<Self, String> {
        let diff_runner =
            GitCommandRunner::with_limits(std::time::Duration::from_secs(30), MAXIMUM_DIFF_BYTES);
        Self::with_runners(runtime, GitCommandRunner::new(), diff_runner)
    }

    pub fn with_runners(
        runtime: GitRuntimeInfo,
        query_runner: GitCommandRunner,
        diff_runner: GitCommandRunner,
    ) -> Result<Self, String> {
        if runtime.executable().is_none() {
            return Err("Git 运行环境不可用。".to_owned());
        }
        Ok(Self {
            runtime,
            query_runner,
            diff_runner,
        })
    }

    pub fn create<C: GitCancellation + ?Sized>(
        &self,
        repository: &GitRepositorySnapshot,
        changed_file: &GitChangedFile,
        options: &GitDiffOptions,
        cancel: &C,
    ) -> GitDiffResult {
        let Some(root) = (repository.kind == GitRepositoryKind::WorkingTree)
            .then_some(repository.repository_root.as_deref())
            .flatten()
            .filter(|root| !root.trim().is_empty())
        else {
            return GitDiffResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "diff 只适用于具有工作区的 Git 仓库。",
            );
        };
        let Some((_, current_path)) = normalize_relative_path(root, &changed_file.relative_path)
        else {
            return GitDiffResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "改动文件路径越过了仓库边界。",
            );
        };
        if options.is_revision_comparison() {
            return self.create_revision_comparison(root, changed_file, options, cancel);
        }
        let current = Path::new(&current_path);
        let new_size = if current.is_file() {
            current
                .metadata()
                .map(|metadata| metadata.len() as i64)
                .unwrap_or(0)
        } else {
            0
        };
        if changed_file.kind != GitChangeKind::Deleted && !current.is_file() {
            return GitDiffResult::failure(
                GitOperationFailureKind::CommandFailed,
                "文件状态已经变化，请刷新 Changes 后重试。",
            );
        }
        let (has_old_side, old_size) = match self.read_old_size(root, changed_file, cancel) {
            Ok(value) => value,
            Err(failure) => return failure,
        };
        if old_size > MAXIMUM_SIDE_BYTES || new_size > MAXIMUM_SIDE_BYTES {
            return GitDiffResult::success(GitDiffDocument {
                status: GitDiffContentStatus::SideTooLarge,
                relative_path: changed_file.relative_path.clone(),
                original_relative_path: changed_file.original_relative_path.clone(),
                old_size,
                new_size,
                unified_patch: None,
                old_line_endings: GitLineEndings::Unknown,
                new_line_endings: GitLineEndings::Unknown,
            });
        }
        let arguments = create_diff_arguments(&current_path, changed_file, options, has_old_side);
        let executable = self.runtime.executable().expect("构造时已校验");
        let result = if has_old_side {
            self.diff_runner.run(
                executable,
                root,
                &arguments,
                GitCommandMode::LocalQuery,
                cancel,
            )
        } else {
            self.diff_runner.run_with_additional_success_exit_codes(
                executable,
                root,
                &arguments,
                GitCommandMode::LocalQuery,
                &[1],
                cancel,
            )
        };
        if !result.is_success() {
            return failure(&result);
        }
        if result.is_output_truncated {
            return GitDiffResult::success(GitDiffDocument {
                status: GitDiffContentStatus::OutputTooLarge,
                relative_path: changed_file.relative_path.clone(),
                original_relative_path: changed_file.original_relative_path.clone(),
                old_size,
                new_size,
                unified_patch: None,
                old_line_endings: GitLineEndings::Unknown,
                new_line_endings: GitLineEndings::Unknown,
            });
        }
        let mut status = if is_binary_patch(&result.standard_output) {
            GitDiffContentStatus::Binary
        } else {
            GitDiffContentStatus::Ready
        };
        if status == GitDiffContentStatus::Ready && current.is_file() && is_binary_file(current) {
            status = GitDiffContentStatus::Binary;
        }
        let old_line_endings = if status == GitDiffContentStatus::Ready && has_old_side {
            let old_path = changed_file
                .original_relative_path
                .as_deref()
                .unwrap_or(&changed_file.relative_path);
            self.read_blob_endings(root, &options.base_revision, old_path, cancel)
        } else {
            GitLineEndings::Unknown
        };
        let new_line_endings = if status == GitDiffContentStatus::Ready && current.is_file() {
            read_file_endings(&current_path)
        } else {
            GitLineEndings::Unknown
        };
        GitDiffResult::success(GitDiffDocument {
            status,
            relative_path: changed_file.relative_path.clone(),
            original_relative_path: changed_file.original_relative_path.clone(),
            old_size,
            new_size,
            unified_patch: Some(result.standard_output),
            old_line_endings,
            new_line_endings,
        })
    }

    fn create_revision_comparison<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        changed_file: &GitChangedFile,
        options: &GitDiffOptions,
        cancel: &C,
    ) -> GitDiffResult {
        let Some(base_revision) = self.resolve_revision(root, &options.base_revision, cancel)
        else {
            return GitDiffResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "无法解析比较的起始版本。",
            );
        };
        let Some(target_revision) = self.resolve_revision(
            root,
            options.target_revision.as_deref().unwrap_or(""),
            cancel,
        ) else {
            return GitDiffResult::failure(
                GitOperationFailureKind::InvalidRequest,
                "无法解析比较的目标版本。",
            );
        };
        let path = &changed_file.relative_path;
        let (has_old_side, old_size) = match self.read_blob_size(root, &base_revision, path, cancel)
        {
            Ok(value) => value,
            Err(failure) => return failure,
        };
        let (has_new_side, new_size) =
            match self.read_blob_size(root, &target_revision, path, cancel) {
                Ok(value) => value,
                Err(failure) => return failure,
            };
        if old_size > MAXIMUM_SIDE_BYTES || new_size > MAXIMUM_SIDE_BYTES {
            return GitDiffResult::success(GitDiffDocument {
                status: GitDiffContentStatus::SideTooLarge,
                relative_path: path.clone(),
                original_relative_path: changed_file.original_relative_path.clone(),
                old_size,
                new_size,
                unified_patch: None,
                old_line_endings: GitLineEndings::Unknown,
                new_line_endings: GitLineEndings::Unknown,
            });
        }
        let mut arguments = base_diff_arguments(options.ignore_whitespace);
        arguments.push(if has_old_side {
            base_revision.clone()
        } else {
            EMPTY_TREE_HASH.to_owned()
        });
        arguments.push(if has_new_side {
            target_revision.clone()
        } else {
            EMPTY_TREE_HASH.to_owned()
        });
        arguments.push("--".to_owned());
        arguments.push(path.clone());
        let executable = self.runtime.executable().expect("构造时已校验");
        let result = self.diff_runner.run(
            executable,
            root,
            &arguments,
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return failure(&result);
        }
        if result.is_output_truncated {
            return GitDiffResult::success(GitDiffDocument {
                status: GitDiffContentStatus::OutputTooLarge,
                relative_path: path.clone(),
                original_relative_path: changed_file.original_relative_path.clone(),
                old_size,
                new_size,
                unified_patch: None,
                old_line_endings: GitLineEndings::Unknown,
                new_line_endings: GitLineEndings::Unknown,
            });
        }
        let status = if is_binary_patch(&result.standard_output) {
            GitDiffContentStatus::Binary
        } else {
            GitDiffContentStatus::Ready
        };
        let old_line_endings = if status == GitDiffContentStatus::Ready && has_old_side {
            self.read_blob_endings(root, &base_revision, path, cancel)
        } else {
            GitLineEndings::Unknown
        };
        let new_line_endings = if status == GitDiffContentStatus::Ready && has_new_side {
            self.read_blob_endings(root, &target_revision, path, cancel)
        } else {
            GitLineEndings::Unknown
        };
        GitDiffResult::success(GitDiffDocument {
            status,
            relative_path: path.clone(),
            original_relative_path: changed_file.original_relative_path.clone(),
            old_size,
            new_size,
            unified_patch: Some(result.standard_output),
            old_line_endings,
            new_line_endings,
        })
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
        if revision.eq_ignore_ascii_case(EMPTY_TREE_HASH) {
            return Some(EMPTY_TREE_HASH.to_owned());
        }
        let executable = self.runtime.executable()?;
        let value = format!("{revision}^{{commit}}");
        let result = self.query_runner.run(
            executable,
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
        if result.is_success() && !result.standard_output.trim().is_empty() {
            Some(result.standard_output.trim().to_owned())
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
    ) -> Result<(bool, i64), GitDiffResult> {
        let executable = self.runtime.executable().expect("构造时已校验");
        let object = format!("{revision}:{relative_path}");
        let result = self.query_runner.run(
            executable,
            root,
            &["cat-file", "-s", &object],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return Ok((false, 0));
        }
        match result.standard_output.trim().parse::<i64>() {
            Ok(size) if size >= 0 => Ok((true, size)),
            _ => Err(GitDiffResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法读取该版本中文件的大小。",
            )),
        }
    }

    fn read_old_size<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        changed_file: &GitChangedFile,
        cancel: &C,
    ) -> Result<(bool, i64), GitDiffResult> {
        if matches!(
            changed_file.kind,
            GitChangeKind::Added | GitChangeKind::Untracked
        ) {
            return Ok((false, 0));
        }
        let old_path = changed_file
            .original_relative_path
            .as_deref()
            .unwrap_or(&changed_file.relative_path);
        let executable = self.runtime.executable().expect("构造时已校验");
        let object = format!("HEAD:{old_path}");
        let result = self.query_runner.run(
            executable,
            root,
            &["cat-file", "-s", &object],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if !result.is_success() {
            return Err(failure(&result));
        }
        match result.standard_output.trim().parse::<i64>() {
            Ok(size) if size >= 0 => Ok((true, size)),
            _ => Err(GitDiffResult::failure(
                GitOperationFailureKind::CommandFailed,
                "无法读取 HEAD 中文件的大小。",
            )),
        }
    }

    fn read_blob_endings<C: GitCancellation + ?Sized>(
        &self,
        root: &str,
        revision: &str,
        relative_path: &str,
        cancel: &C,
    ) -> GitLineEndings {
        let executable = self.runtime.executable().expect("构造时已校验");
        let object = format!("{revision}:{relative_path}");
        let result = self.diff_runner.run_with_raw_output(
            executable,
            root,
            &["cat-file", "blob", &object],
            GitCommandMode::LocalQuery,
            cancel,
        );
        if result.is_success() && !result.is_output_truncated {
            if let Some(bytes) = result.raw_standard_output.as_deref() {
                if bytes.len() as i64 <= MAXIMUM_SIDE_BYTES {
                    return detect_line_endings(bytes);
                }
            }
        }
        GitLineEndings::Unknown
    }
}

fn base_diff_arguments(ignore_whitespace: bool) -> Vec<String> {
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
    if ignore_whitespace {
        arguments.push("--ignore-all-space".to_owned());
    }
    arguments
}

fn create_diff_arguments(
    current_path: &str,
    changed_file: &GitChangedFile,
    options: &GitDiffOptions,
    has_old_side: bool,
) -> Vec<String> {
    let mut arguments = base_diff_arguments(options.ignore_whitespace);
    if !has_old_side {
        arguments.push("--no-index".to_owned());
        arguments.push("--".to_owned());
        arguments.push("/dev/null".to_owned());
        arguments.push(current_path.to_owned());
        return arguments;
    }
    let base_revision = if options.base_revision.trim().is_empty() {
        "HEAD"
    } else {
        options.base_revision.as_str()
    };
    arguments.push(base_revision.to_owned());
    arguments.push("--".to_owned());
    if let Some(original) = changed_file
        .original_relative_path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
    {
        arguments.push(original.to_owned());
    }
    arguments.push(changed_file.relative_path.clone());
    arguments
}

/// 识别 Git 二进制摘要（含二进制补丁输出）。
pub fn is_binary_patch(patch: &str) -> bool {
    patch.contains("Binary files ") || patch.contains("GIT binary patch")
}

fn is_binary_file(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut buffer = [0u8; 8192];
    let Ok(read) = file.read(&mut buffer) else {
        return false;
    };
    buffer[..read].contains(&0)
}

fn read_file_endings(path: &str) -> GitLineEndings {
    let Ok(metadata) = fs::metadata(path) else {
        return GitLineEndings::Unknown;
    };
    if metadata.len() as i64 > MAXIMUM_SIDE_BYTES {
        return GitLineEndings::Unknown;
    }
    fs::read(path)
        .map(|bytes| detect_line_endings(&bytes))
        .unwrap_or(GitLineEndings::Unknown)
}

/// 与文档行尾检测保持同值语义：LF → Lf，CRLF → CrLf，CR → Cr，混合 → Mixed。
pub fn detect_line_endings(bytes: &[u8]) -> GitLineEndings {
    let mut kinds = 0u8;
    let mut index = 0usize;
    while index < bytes.len() {
        let next = bytes[index..]
            .iter()
            .position(|byte| *byte == b'\r' || *byte == b'\n');
        let Some(offset) = next else {
            break;
        };
        index += offset;
        if bytes[index] == b'\n' {
            kinds |= 1;
            index += 1;
        } else if index + 1 < bytes.len() && bytes[index + 1] == b'\n' {
            kinds |= 2;
            index += 2;
        } else {
            kinds |= 4;
            index += 1;
        }
        if kinds & (kinds - 1) != 0 {
            return GitLineEndings::Mixed;
        }
    }
    match kinds {
        1 => GitLineEndings::Lf,
        2 => GitLineEndings::CrLf,
        4 => GitLineEndings::Cr,
        _ => GitLineEndings::None,
    }
}

fn failure(result: &GitCommandResult) -> GitDiffResult {
    GitDiffResult::failure(
        result.failure_kind.normalized(),
        result.error_message.clone(),
    )
}
