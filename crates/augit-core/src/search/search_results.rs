//! 文件名搜索与文本搜索结果模型。

use super::search_options::SearchOptions;
use serde::{Deserialize, Serialize};

/// 单个文件名搜索匹配及其相关度分数（越小越相关）。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchResult {
    /// 相对工作区根目录的路径。
    pub relative_path: String,
    /// 相关度分数，越小越相关。
    pub score: i32,
}

impl FileSearchResult {
    /// 创建文件名匹配。
    pub fn new(relative_path: impl Into<String>, score: i32) -> Self {
        Self {
            relative_path: relative_path.into(),
            score,
        }
    }
}

/// 文件名搜索的结果集与终止标记。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchResultSet {
    /// 已收集的匹配。
    pub matches: Vec<FileSearchResult>,
    /// 是否因 15 秒超时而结束。
    pub is_timed_out: bool,
    /// 是否被用户取消。
    pub is_cancelled: bool,
    /// 搜索进程错误信息；没有错误时为 `None`。
    pub error_message: Option<String>,
}

impl FileSearchResultSet {
    /// 创建文件名搜索结果集。
    pub fn new(
        matches: Vec<FileSearchResult>,
        is_timed_out: bool,
        is_cancelled: bool,
        error_message: Option<String>,
    ) -> Self {
        Self {
            matches,
            is_timed_out,
            is_cancelled,
            error_message,
        }
    }

    /// 返回状态说明：超时优先于取消，取消优先于进程错误。
    pub fn notice(&self) -> Option<&str> {
        if self.is_timed_out {
            Some(SearchOptions::SEARCH_TIMED_OUT_MESSAGE)
        } else if self.is_cancelled {
            Some(SearchOptions::SEARCH_CANCELLED_MESSAGE)
        } else {
            self.error_message.as_deref()
        }
    }
}

/// 单条全文搜索匹配。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextSearchMatch {
    /// 相对工作区根目录的路径。
    pub relative_path: String,
    /// 行号（从 1 开始）。
    pub line_number: i32,
    /// 列号（从 1 开始）。
    pub column_number: i32,
    /// 不含末尾换行的行文本。
    pub line_text: String,
}

impl TextSearchMatch {
    /// 创建单条文本匹配。
    pub fn new(
        relative_path: impl Into<String>,
        line_number: i32,
        column_number: i32,
        line_text: impl Into<String>,
    ) -> Self {
        Self {
            relative_path: relative_path.into(),
            line_number,
            column_number,
            line_text: line_text.into(),
        }
    }
}

/// 全仓文本搜索的分页结果集与终止标记。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextSearchResult {
    /// 当前页的匹配；截断、超时或取消时保留此前已完成的结果。
    pub matches: Vec<TextSearchMatch>,
    /// 当前页已取满且仍有下一条结果；可由界面继续搜索下一页。
    pub is_truncated: bool,
    /// 是否因 15 秒超时而结束。
    pub is_timed_out: bool,
    /// 是否被用户取消。
    pub is_cancelled: bool,
    /// 搜索进程错误或超时/取消状态说明；没有说明时为 `None`。
    pub error_message: Option<String>,
}

impl TextSearchResult {
    /// 创建文本搜索结果集。
    pub fn new(
        matches: Vec<TextSearchMatch>,
        is_truncated: bool,
        is_timed_out: bool,
        is_cancelled: bool,
        error_message: Option<String>,
    ) -> Self {
        Self {
            matches,
            is_truncated,
            is_timed_out,
            is_cancelled,
            error_message,
        }
    }

    /// 返回状态说明：截断说明优先，其次为服务写入的错误或取消/超时说明。
    pub fn notice(&self) -> Option<&str> {
        if self.is_truncated {
            Some(SearchOptions::RESULTS_TRUNCATED_MESSAGE)
        } else {
            self.error_message.as_deref()
        }
    }
}
