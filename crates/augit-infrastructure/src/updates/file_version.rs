//! 读取 PE 文件版本资源中的 ProductVersion，用于校验暂存包内的 Augit.exe。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

/// 可注入的暂存包版本探测接口；默认实现读取 Windows PE 版本资源。
pub trait ExecutableVersionProbe: Send + Sync {
    fn product_version(&self, executable: &Path) -> Option<String>;
}

/// 默认 PE 版本资源读取器。
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsFileVersionProbe;

impl ExecutableVersionProbe for WindowsFileVersionProbe {
    fn product_version(&self, executable: &Path) -> Option<String> {
        read_file_product_version(executable)
    }
}

/// 读取 `ProductVersion` 字符串；没有版本资源时返回 `None`。
pub fn read_file_product_version(executable: &Path) -> Option<String> {
    let path_wide: Vec<u16> = executable
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR::from_raw(path_wide.as_ptr()), None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    unsafe {
        GetFileVersionInfoW(
            PCWSTR::from_raw(path_wide.as_ptr()),
            None,
            size,
            data.as_mut_ptr().cast(),
        )
    }
    .ok()?;

    let mut translations: Vec<(u16, u16)> = Vec::new();
    if let Some(bytes) = query_version_string(&data, "\\VarFileInfo\\Translation") {
        let mut index = 0usize;
        while index + 4 <= bytes.len() {
            let language = u16::from_le_bytes([bytes[index], bytes[index + 1]]);
            let codepage = u16::from_le_bytes([bytes[index + 2], bytes[index + 3]]);
            translations.push((language, codepage));
            index += 4;
        }
    }
    // 某些资源只提供英文标准代码页；补充常见组合作为回退查询。
    for fallback in [(0x0409u16, 0x04B0u16), (0x0409, 0x04E4), (0x0000, 0x04B0)] {
        if !translations.contains(&fallback) {
            translations.push(fallback);
        }
    }
    for (language, codepage) in translations {
        let key = format!("\\StringFileInfo\\{language:04x}{codepage:04x}\\ProductVersion");
        if let Some(value) = query_version_string(&data, &key) {
            let text = String::from_utf16_lossy(
                &value
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .take_while(|unit| *unit != 0)
                    .collect::<Vec<_>>(),
            );
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

fn query_version_string<'a>(data: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let key_wide: Vec<u16> = key.encode_utf16().chain(std::iter::once(0)).collect();
    let mut pointer: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut length = 0u32;
    let found = unsafe {
        VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR::from_raw(key_wide.as_ptr()),
            &mut pointer,
            &mut length,
        )
    };
    if found.0 == 0 || pointer.is_null() || length == 0 {
        return None;
    }
    // 指针指向调用方拥有的版本资源缓冲区内部，生命周期跟随 data。
    let bytes = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length as usize) };
    Some(bytes)
}
