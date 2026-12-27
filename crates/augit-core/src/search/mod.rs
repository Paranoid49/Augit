//! 搜索参数与结果状态模型。

mod search_options;
mod search_results;

pub use search_options::SearchOptions;
pub use search_results::{
    FileSearchResult, FileSearchResultSet, TextSearchMatch, TextSearchResult,
};
