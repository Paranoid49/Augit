//! Augit 的纯领域规则。
//!
//! 本 crate 不访问文件系统、不启动进程、不依赖界面技术，便于对外壳和基础设施做单元测试。

pub mod documents;
pub mod files;
pub mod git;
pub mod search;
