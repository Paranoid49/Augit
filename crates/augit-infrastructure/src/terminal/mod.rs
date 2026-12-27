//! ConPTY 终端会话、shell 解析与工作区会话锁。
//!
//! 终端实现只依赖 Win32 与标准库；网页桥接层负责把请求参数映射到这里的稳定类型。

mod launch;
mod prompt;
mod registry;
mod session;

pub use launch::{
    CommandLineParse, TerminalLaunchInfo, TerminalLaunchResult, TerminalShellIds,
    TerminalShellListEntry, TerminalShellResolver, TerminalShellSettings,
};
pub use prompt::TerminalPromptTracker;
pub use registry::{TerminalSessionLease, TerminalSessionRegistry};
pub use session::{
    ConPtyTerminalSession, TerminalError, TerminalRead, TerminalStatus, DEFAULT_OUTPUT_MAX_UNITS,
    DEFAULT_OUTPUT_TRIM_SLACK_UNITS,
};
