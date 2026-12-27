//! 按需枚举本机字体族，供设置页字体清单使用。

use std::sync::OnceLock;

use windows::Win32::Foundation::LPARAM;
use windows::Win32::Graphics::Gdi::{
    EnumFontFamiliesExW, GetDC, ReleaseDC, DEFAULT_CHARSET, LOGFONTW,
};

static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();

/// 返回缓存后的字体族名称；只缓存名称，设备上下文在枚举结束后立即释放。
pub fn families() -> &'static [String] {
    FAMILIES.get_or_init(read_families)
}

fn read_families() -> Vec<String> {
    let mut collected: Vec<String> = Vec::new();
    unsafe {
        let context = GetDC(None);
        if context.is_invalid() {
            return collected;
        }

        let filter = LOGFONTW {
            lfCharSet: DEFAULT_CHARSET,
            ..Default::default()
        };
        let _ = EnumFontFamiliesExW(
            context,
            &filter,
            Some(collect_font),
            LPARAM((&mut collected as *mut Vec<String>) as isize),
            0,
        );
        let _ = ReleaseDC(None, context);
    }

    collected.sort_by(|left, right| {
        left.to_lowercase()
            .cmp(&right.to_lowercase())
            .then_with(|| left.cmp(right))
    });
    collected.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    collected
}

unsafe extern "system" fn collect_font(
    font: *const LOGFONTW,
    _metrics: *const windows::Win32::Graphics::Gdi::TEXTMETRICW,
    _font_type: u32,
    parameter: LPARAM,
) -> i32 {
    if font.is_null() || parameter.0 == 0 {
        return 1;
    }
    let collected = &mut *(parameter.0 as *mut Vec<String>);
    let face = &(*font).lfFaceName;
    let end = face
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(face.len());
    let name = String::from_utf16_lossy(&face[..end]).trim().to_owned();
    if !name.is_empty() && !name.starts_with('@') {
        collected.push(name);
    }
    1
}
