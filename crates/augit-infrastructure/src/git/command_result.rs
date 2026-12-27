//! Git 子进程执行模式与结果。

use augit_core::git::GitOperationFailureKind;

/// 命令类别决定是否附加只读锁规避环境，以及是否套用默认只读超时。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitCommandMode {
    LocalQuery,
    LocalWrite,
    Network,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommandResult {
    pub exit_code: Option<i32>,
    pub standard_output: String,
    pub error_message: String,
    pub failure_kind: GitOperationFailureKind,
    pub is_output_truncated: bool,
    pub is_error_truncated: bool,
    pub raw_standard_output: Option<Vec<u8>>,
}

impl GitCommandResult {
    pub fn is_success(&self) -> bool {
        self.exit_code.is_some() && self.failure_kind == GitOperationFailureKind::None
    }

    pub(crate) fn failed_to_start(message: impl Into<String>) -> Self {
        Self {
            exit_code: None,
            standard_output: String::new(),
            error_message: message.into(),
            failure_kind: GitOperationFailureKind::CommandFailed,
            is_output_truncated: false,
            is_error_truncated: false,
            raw_standard_output: None,
        }
    }

    pub(crate) fn cancelled(message: impl Into<String>, timed_out: bool) -> Self {
        Self {
            exit_code: None,
            standard_output: String::new(),
            error_message: message.into(),
            failure_kind: if timed_out {
                GitOperationFailureKind::TimedOut
            } else {
                GitOperationFailureKind::Cancelled
            },
            is_output_truncated: false,
            is_error_truncated: false,
            raw_standard_output: None,
        }
    }

    /// 构造用于服务层短路分支的合成结果（不会启动进程）。
    pub fn synthetic_failure(
        exit_code: Option<i32>,
        error_message: impl Into<String>,
        failure_kind: GitOperationFailureKind,
    ) -> Self {
        Self {
            exit_code,
            standard_output: String::new(),
            error_message: error_message.into(),
            failure_kind,
            is_output_truncated: false,
            is_error_truncated: false,
            raw_standard_output: None,
        }
    }
}
