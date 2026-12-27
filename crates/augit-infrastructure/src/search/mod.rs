//! ripgrep 搜索服务：定位随包 `rg.exe`、文件名搜索、全仓文本搜索与进程树取消。

mod process;
mod service;

pub use process::{run_configured_process, ProcessRunError, ProcessRunResult, PROCESS_ERROR_LIMIT};
pub use service::{
    locate_rg, locate_rg_from, normalize_relative_path, resolve_rg_path, RipgrepSearchService,
};
