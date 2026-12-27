//! PNG、JPEG 与 BMP 的尺寸读取。

use super::classification::DocumentKind;
use serde::{Deserialize, Serialize};

/// 图片的像素尺寸。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ImageDimensions {
    /// 像素宽度。
    pub width: i32,
    /// 像素高度。
    pub height: i32,
}

impl ImageDimensions {
    /// 返回像素总数；使用 64 位无符号整数，避免大尺寸相乘溢出。
    pub fn pixel_count(&self) -> u64 {
        if self.width <= 0 || self.height <= 0 {
            return 0;
        }
        u64::from(self.width as u32) * u64::from(self.height as u32)
    }
}

/// 从图片头部读取尺寸；只支持受预览支持的 PNG、JPEG 和 BMP。
pub struct ImageDimensionsReader;

impl ImageDimensionsReader {
    /// 按文档类型读取图片尺寸，非法或截断的头部返回 `None`。
    ///
    /// GIF 与 WebP 仍可被分类为对应二进制类型，但本读取器与原 C# 规则一致，不对它们返回尺寸。
    pub fn try_read(kind: DocumentKind, content: &[u8]) -> Option<ImageDimensions> {
        match kind {
            DocumentKind::Png => try_read_png(content),
            DocumentKind::Bmp => try_read_bmp(content),
            DocumentKind::Jpeg => try_read_jpeg(content),
            _ => None,
        }
    }
}

fn create(width: i32, height: i32) -> Option<ImageDimensions> {
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(ImageDimensions { width, height })
}

fn try_read_png(content: &[u8]) -> Option<ImageDimensions> {
    if content.len() < 24 {
        return None;
    }
    let width = i32::from_be_bytes([content[16], content[17], content[18], content[19]]);
    let height = i32::from_be_bytes([content[20], content[21], content[22], content[23]]);
    create(width, height)
}

fn try_read_bmp(content: &[u8]) -> Option<ImageDimensions> {
    if content.len() < 26 {
        return None;
    }
    let width = i32::from_le_bytes([content[18], content[19], content[20], content[21]]);
    let raw_height = i32::from_le_bytes([content[22], content[23], content[24], content[25]]);
    if raw_height == i32::MIN {
        return None;
    }
    create(width, raw_height.abs())
}

fn try_read_jpeg(content: &[u8]) -> Option<ImageDimensions> {
    let mut offset = 2usize;
    while offset + 4 <= content.len() {
        if content[offset] != 0xFF {
            offset += 1;
            continue;
        }

        let mut marker = content[offset + 1];
        offset += 2;
        while marker == 0xFF && offset < content.len() {
            marker = content[offset];
            offset += 1;
        }

        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }

        if offset + 2 > content.len() {
            break;
        }

        let segment_length = u16::from_be_bytes([content[offset], content[offset + 1]]) as usize;
        if segment_length < 2 || offset + segment_length > content.len() {
            break;
        }

        if is_start_of_frame(marker) && segment_length >= 7 {
            let height = u16::from_be_bytes([content[offset + 3], content[offset + 4]]) as i32;
            let width = u16::from_be_bytes([content[offset + 5], content[offset + 6]]) as i32;
            return create(width, height);
        }

        offset += segment_length;
    }
    None
}

fn is_start_of_frame(marker: u8) -> bool {
    (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC
}
