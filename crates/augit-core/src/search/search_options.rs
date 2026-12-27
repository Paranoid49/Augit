//! 搜索参数、上限与状态文案。

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// 文件名搜索与全仓文本搜索的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOptions {
    /// 搜索关键词或正则表达式。
    pub query: String,
    /// 是否区分大小写；默认不区分。
    #[serde(default)]
    pub match_case: bool,
    /// 是否仅匹配完整单词。
    #[serde(default)]
    pub match_whole_word: bool,
    /// 是否把查询按正则表达式解释；默认按普通文本（固定字符串）匹配。
    #[serde(default)]
    pub use_regular_expression: bool,
    /// 全文搜索是否包含被 `.gitignore` 忽略的文件；`.git` 始终排除。
    #[serde(default)]
    pub include_ignored_files: bool,
    /// 单次请求最多返回的文本结果数，默认 [`Self::MAXIMUM_TEXT_RESULTS`]。
    #[serde(default = "default_maximum_results")]
    pub maximum_results: usize,
    /// 跳过前面多少条文本结果，用于“继续搜索”分页。
    #[serde(default)]
    pub skip_results: usize,
}

fn default_maximum_results() -> usize {
    SearchOptions::MAXIMUM_TEXT_RESULTS
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self::new("")
    }
}

impl SearchOptions {
    /// 快速打开（Go to File）最多返回的文件条目数。
    pub const MAXIMUM_FILE_RESULTS: usize = 30;
    /// 全仓文本搜索单次请求的默认结果上限与分页大小上限。
    pub const MAXIMUM_TEXT_RESULTS: usize = 1000;
    /// 单次搜索的最长等待时间。
    pub const TIMEOUT: Duration = Duration::from_secs(15);
    /// 文本结果到达分页上限且仍有更多结果时的说明。
    pub const RESULTS_TRUNCATED_MESSAGE: &'static str =
        "结果超过 1000 条，可以继续搜索，或缩小范围与关键词。";
    /// 搜索超时后的状态文案；已完成的结果应继续保留。
    pub const SEARCH_TIMED_OUT_MESSAGE: &'static str = "搜索超时，已保留完成的结果。";
    /// 用户取消搜索后的状态文案。
    pub const SEARCH_CANCELLED_MESSAGE: &'static str = "搜索已取消。";

    /// 以默认开关和默认分页参数创建搜索选项。
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            match_case: false,
            match_whole_word: false,
            use_regular_expression: false,
            include_ignored_files: false,
            maximum_results: Self::MAXIMUM_TEXT_RESULTS,
            skip_results: 0,
        }
    }

    /// 查询是否为空；空查询不启动搜索。
    pub fn is_empty(&self) -> bool {
        self.query.is_empty()
    }

    /// 实际执行分页时使用的页大小，至少为 1，与既有实现一致。
    pub fn effective_maximum_results(&self) -> usize {
        self.maximum_results.max(1)
    }
}
