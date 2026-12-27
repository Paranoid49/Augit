//! 只读文档读取服务与桥接所需的图片负载。

mod service;

pub use service::{image_mime, read, DocumentReadData, ReadOnlyDocumentService};
