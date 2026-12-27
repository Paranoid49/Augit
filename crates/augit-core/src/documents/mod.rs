//! 文档分类、编码、换行、图片尺寸与 JSON 展示规则。

mod classification;
mod image_dimensions;
mod json_display;
mod limits;
mod line_endings;
mod read_result;

pub use classification::{
    DocumentClassification, DocumentClassifier, DocumentKind, DocumentTextEncoding, TextDecodeError,
};
pub use image_dimensions::{ImageDimensions, ImageDimensionsReader};
pub use json_display::{JsonDisplayFormatter, JsonDisplayResult};
pub use limits::DocumentLimits;
pub use line_endings::{DocumentLineEndingDetector, DocumentLineEndings};
pub use read_result::{DocumentReadResult, DocumentReadStatus};
