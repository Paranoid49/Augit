//! 文件名搜索与全仓文本搜索的 ripgrep 参数映射、结果排序和状态映射。

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use augit_core::search::{
    FileSearchResult, FileSearchResultSet, SearchOptions, TextSearchMatch, TextSearchResult,
};
use serde_json::Value;

use crate::files::path_util;
use crate::search::process::{run_configured_process, ProcessRunError};

/// 查找随包 `rg.exe`：先可执行文件同目录 `tools\rg.exe`，其次 `PATH`。
pub fn locate_rg() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    locate_rg_from(&exe_dir, std::env::var_os("PATH").as_deref())
}

pub fn resolve_rg_path() -> Option<PathBuf> {
    locate_rg()
}

/// 可测试的定位入口：给定可执行文件目录与 PATH 文本。
pub fn locate_rg_from(exe_dir: &Path, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let bundled = exe_dir.join("tools").join("rg.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    let path_env = path_env?;
    for directory in std::env::split_paths(path_env) {
        if directory.as_os_str().is_empty() {
            continue;
        }
        let candidate = directory.join("rg.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub struct RipgrepSearchService {
    executable_path: PathBuf,
}

impl RipgrepSearchService {
    pub fn new(executable_path: impl AsRef<Path>) -> Self {
        let raw = executable_path.as_ref();
        let executable_path = path_util::full_path(raw).unwrap_or_else(|_| raw.to_path_buf());
        Self { executable_path }
    }

    pub fn with_located() -> Option<Self> {
        locate_rg().map(Self::new)
    }

    pub fn executable_path(&self) -> &Path {
        &self.executable_path
    }

    /// 文件名搜索，只返回排序后的匹配；取消时返回已完成的部分结果。
    pub fn search_files(&self, workspace_root: &Path, query: &str) -> Vec<FileSearchResult> {
        self.search_files_with_status(workspace_root, query, &|| false)
            .matches
    }

    pub fn search_files_with_status(
        &self,
        workspace_root: &Path,
        query: &str,
        cancel: &dyn Fn() -> bool,
    ) -> FileSearchResultSet {
        let Ok(workspace) = path_util::full_path(workspace_root) else {
            return FileSearchResultSet::new(
                Vec::new(),
                false,
                false,
                Some("搜索进程执行失败。".to_owned()),
            );
        };
        let arguments: Vec<String> = [
            "--no-config",
            "--files",
            "--hidden",
            "--no-messages",
            "--glob",
            "!.git/**",
            ".",
        ]
        .iter()
        .map(|value| (*value).to_owned())
        .collect();

        let mut matches: Vec<FileSearchResult> =
            Vec::with_capacity(SearchOptions::MAXIMUM_FILE_RESULTS);
        let mut timed_out = false;
        let mut cancelled = false;
        let mut error: Option<String> = None;

        let run = run_configured_process(
            &self.executable_path,
            &arguments,
            Some(&workspace),
            |line| {
                let relative_path = normalize_relative_path(line);
                let score = score_file(&relative_path, query);
                if score < 0 {
                    return true;
                }
                let candidate = FileSearchResult::new(relative_path, score);
                if matches.len() < SearchOptions::MAXIMUM_FILE_RESULTS {
                    matches.push(candidate);
                } else if let Some((worst_index, worst)) = matches
                    .iter()
                    .enumerate()
                    .max_by(|(_, left), (_, right)| compare_files(left, right))
                {
                    if compare_files(&candidate, worst) == Ordering::Less {
                        matches[worst_index] = candidate;
                    }
                }
                true
            },
            cancel,
            SearchOptions::TIMEOUT,
            None,
        );

        match run {
            Ok(result) => {
                if result.exit_code != 0 && result.exit_code != 1 {
                    error = Some(if result.error.trim().is_empty() {
                        "搜索进程执行失败。".to_owned()
                    } else {
                        result.error.trim().to_owned()
                    });
                }
            }
            Err(ProcessRunError::Cancelled) => cancelled = true,
            Err(ProcessRunError::TimedOut) => timed_out = true,
            Err(ProcessRunError::Failed(message)) => error = Some(message),
        }

        matches.sort_by(compare_files);
        FileSearchResultSet::new(matches, timed_out, cancelled, error)
    }

    /// 全仓文本搜索；使用核心 `SearchOptions` 映射参数并保留分页/超时/取消状态。
    pub fn search_text(
        &self,
        workspace_root: &Path,
        options: &SearchOptions,
        cancel: &dyn Fn() -> bool,
    ) -> TextSearchResult {
        if options.is_empty() {
            return TextSearchResult::default();
        }
        self.search_text_with_timeout(workspace_root, options, cancel, SearchOptions::TIMEOUT)
    }

    pub fn search_text_uncancellable(
        &self,
        workspace_root: &Path,
        options: &SearchOptions,
    ) -> TextSearchResult {
        self.search_text(workspace_root, options, &|| false)
    }

    /// 与 [`Self::search_text`] 相同，但允许调用方指定超时（测试及受控嵌入环境使用）。
    pub fn search_text_with_timeout(
        &self,
        workspace_root: &Path,
        options: &SearchOptions,
        cancel: &dyn Fn() -> bool,
        timeout: Duration,
    ) -> TextSearchResult {
        let Ok(workspace) = path_util::full_path(workspace_root) else {
            return TextSearchResult::new(
                Vec::new(),
                false,
                false,
                false,
                Some("搜索进程执行失败。".to_owned()),
            );
        };
        let mut arguments: Vec<String> = [
            "--no-config",
            "--json",
            "--hidden",
            "--no-messages",
            "--glob",
            "!.git/**",
        ]
        .iter()
        .map(|value| (*value).to_owned())
        .collect();
        if options.include_ignored_files {
            arguments.push("--no-ignore".to_owned());
        }
        if !options.match_case {
            arguments.push("--ignore-case".to_owned());
        }
        if options.match_whole_word {
            arguments.push("--word-regexp".to_owned());
        }
        if !options.use_regular_expression {
            arguments.push("--fixed-strings".to_owned());
        }
        arguments.push("--".to_owned());
        arguments.push(options.query.clone());
        arguments.push(".".to_owned());

        let mut matches: Vec<TextSearchMatch> = Vec::new();
        let mut skipped = 0usize;
        let maximum = options.effective_maximum_results();
        let mut truncated = false;
        let mut timed_out = false;
        let mut cancelled = false;
        let mut error: Option<String> = None;

        let run = run_configured_process(
            &self.executable_path,
            &arguments,
            Some(&workspace),
            |line| {
                let Some(found) = parse_match(line) else {
                    return true;
                };
                if skipped < options.skip_results {
                    skipped += 1;
                    return true;
                }
                if matches.len() >= maximum {
                    truncated = true;
                    return false;
                }
                matches.push(found);
                true
            },
            cancel,
            timeout,
            None,
        );

        match run {
            Ok(result) => {
                if result.exit_code != 0 && result.exit_code != 1 && !truncated {
                    error = Some(if result.error.trim().is_empty() {
                        "搜索进程执行失败。".to_owned()
                    } else {
                        result.error.trim().to_owned()
                    });
                }
            }
            Err(ProcessRunError::Cancelled) => cancelled = true,
            Err(ProcessRunError::TimedOut) => {
                timed_out = true;
                error = Some(SearchOptions::SEARCH_TIMED_OUT_MESSAGE.to_owned());
            }
            Err(ProcessRunError::Failed(message)) => error = Some(message),
        }

        TextSearchResult::new(matches, truncated, timed_out, cancelled, error)
    }
}

/// 去掉 ripgrep 在 Windows 可能输出的 `./` 或 `.\` 前缀。
pub fn normalize_relative_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("./").or_else(|| path.strip_prefix(".\\")) {
        rest.to_owned()
    } else {
        path.to_owned()
    }
}

fn compare_files(left: &FileSearchResult, right: &FileSearchResult) -> Ordering {
    left.score
        .cmp(&right.score)
        .then_with(|| left.relative_path.len().cmp(&right.relative_path.len()))
        .then_with(|| {
            left.relative_path
                .to_lowercase()
                .cmp(&right.relative_path.to_lowercase())
        })
}

fn score_file(relative_path: &str, query: &str) -> i32 {
    if query.is_empty() {
        return 10;
    }
    let file_name = Path::new(relative_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| relative_path.to_owned());
    let file_name_lower = file_name.to_lowercase();
    let query_lower = query.to_lowercase();
    if file_name_lower == query_lower {
        0
    } else if file_name_lower.starts_with(&query_lower) {
        1
    } else if file_name_lower.contains(&query_lower) {
        2
    } else {
        -1
    }
}

fn parse_match(line: &str) -> Option<TextSearchMatch> {
    let root: Value = serde_json::from_str(line).ok()?;
    if root.get("type")?.as_str()? != "match" {
        return None;
    }
    let data = root.get("data")?;
    let path = data.get("path")?.get("text")?.as_str()?;
    let line_text = data.get("lines")?.get("text")?.as_str()?;
    let line_number = data.get("line_number")?.as_i64()?;
    let line_number = i32::try_from(line_number).ok()?;
    let column = data
        .get("submatches")?
        .as_array()?
        .first()
        .and_then(|submatch| submatch.get("start"))
        .and_then(Value::as_i64)
        .map(|start| (start + 1) as i32)
        .unwrap_or(1);
    let cleaned_line = line_text.trim_end_matches(['\r', '\n']).to_owned();
    Some(TextSearchMatch::new(
        normalize_relative_path(path),
        line_number,
        column,
        cleaned_line,
    ))
}
