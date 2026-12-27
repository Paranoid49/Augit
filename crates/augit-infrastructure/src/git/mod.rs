//! 本机 Git 进程与仓库能力。
//!
//! 所有服务均为同步阻塞 API；调用方（外壳桥接层）负责在工作线程执行，
//! 并通过协作取消令牌停止子进程。输出与错误信息统一经过脱敏。

mod cancel;
mod command_result;
mod command_runner;
mod commit_service;
mod conflict_index;
mod diff_service;
mod history_service;
mod locator;
mod metadata_watcher;
mod operation_service;
mod paths;
mod recycle;
mod reference_service;
mod remote_service;
mod repository_service;
mod sanitizer;
mod status_service;
mod terminal_sessions;
mod workspace_state_service;
mod worktree_service;

pub use cancel::{GitCancelToken, GitCancellation, NoCancellation};
pub use command_result::{GitCommandMode, GitCommandResult};
pub use command_runner::GitCommandRunner;
pub use commit_service::GitCommitService;
pub use conflict_index::{parse_conflict_index, GitConflictIndexEntry};
pub use diff_service::{detect_line_endings, is_binary_patch, GitDiffService, EMPTY_TREE_HASH};
pub use history_service::{parse_blame, parse_changed_files, parse_history, GitHistoryService};
pub use locator::GitExecutableLocator;
pub use metadata_watcher::GitMetadataWatcher;
pub use operation_service::GitOperationService;
pub use paths::{natural_name_compare, normalize_full_path, path_is_within, paths_equal};
pub use recycle::{move_to_recycle_bin, RecycleBinResult, RecycleMove};
pub use reference_service::{parse_branches, parse_tags, GitReferenceService};
pub use remote_service::{parse_remotes, GitRemoteService};
pub use repository_service::{detect_operation, GitRepositoryService};
pub use sanitizer::sanitize_output;
pub use status_service::{parse_status, GitStatusService};
pub use terminal_sessions::{GitTerminalSessionLease, GitTerminalSessions};
pub use workspace_state_service::{
    is_stash_reference, parse_stash_subject, parse_stashes, GitWorkspaceStateService,
};
pub use worktree_service::{parse_worktrees, GitWorktreeService};
