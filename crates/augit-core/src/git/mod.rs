//! Git 数据模型、解析与校验规则。
//!
//! 本模块只包含纯数据与纯算法，不启动进程、不访问文件系统；
//! 日期按 RFC 3339 字符串保存，避免核心规则依赖具体时间库。

pub mod commit;
pub mod diff;
pub mod diff_navigation;
pub mod diff_parser;
pub mod history;
pub mod operation;
pub mod reference;
pub mod remote;
pub mod repository;
pub mod runtime;
pub mod status;
pub mod validation;
pub mod version;
pub mod word_diff;
pub mod workspace;

pub use commit::*;
pub use diff::*;
pub use diff_navigation::*;
pub use diff_parser::*;
pub use history::*;
pub use operation::*;
pub use reference::*;
pub use remote::*;
pub use repository::*;
pub use runtime::*;
pub use status::*;
pub use validation::*;
pub use version::*;
pub use word_diff::*;
pub use workspace::*;
