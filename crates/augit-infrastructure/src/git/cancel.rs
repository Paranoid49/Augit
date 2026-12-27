//! 协作取消令牌：支持直接关闭、共享取消或由调用方闭包适配外壳令牌。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Git 服务读取的取消状态。
pub trait GitCancellation: Send + Sync {
    fn is_cancelled(&self) -> bool;
}

impl GitCancellation for GitCancelToken {
    fn is_cancelled(&self) -> bool {
        GitCancelToken::is_cancelled(self)
    }
}

impl<F> GitCancellation for F
where
    F: Fn() -> bool + Send + Sync + ?Sized,
{
    fn is_cancelled(&self) -> bool {
        self()
    }
}

/// 永不取消的占位令牌，用于本地收尾读取和单元测试。
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCancellation;

impl GitCancellation for NoCancellation {
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// 可跨线程克隆的取消令牌，与外壳层 `CancelToken` 同形。
#[derive(Debug, Clone, Default)]
pub struct GitCancelToken {
    cancelled: Arc<AtomicBool>,
}

impl GitCancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}
