//! 更新包 ZIP 预检与安全解压。
//!
//! 不新增解压 crate：先自行校验中央目录、条目数、展开大小、路径越界及符号链接，
//! 再调用 Windows 自带的 `tar.exe`（bsdtar）解压，最后复核落盘目录。

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAXIMUM_EXTRACTED_BYTES: u64 = 300 * 1024 * 1024;
const MAXIMUM_ARCHIVE_ENTRIES: usize = 20_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;

pub(crate) fn extract_zip_safely(archive_path: &Path, destination: &Path) -> Result<(), String> {
    validate_archive(archive_path)?;
    fs::create_dir_all(destination).map_err(|error| format!("无法创建更新包解压目录：{error}"))?;
    let tar = find_tar();
    let output = Command::new(&tar)
        .arg("-xf")
        .arg(archive_path)
        .arg("-C")
        .arg(destination)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("无法启动系统 tar.exe 解压更新包：{error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        return Err(if detail.is_empty() {
            format!(
                "系统 tar.exe 解压更新包失败（退出码 {:?}）。",
                output.status.code()
            )
        } else {
            format!("系统 tar.exe 解压更新包失败：{detail}")
        });
    }
    validate_extracted_tree(destination)?;
    Ok(())
}

fn find_tar() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let system_tar = root.join("System32").join("tar.exe");
    if system_tar.is_file() {
        system_tar
    } else {
        PathBuf::from("tar.exe")
    }
}

fn validate_archive(path: &Path) -> Result<(), String> {
    let mut file = File::open(path).map_err(|error| format!("无法打开更新包：{error}"))?;
    let length = file
        .metadata()
        .map_err(|error| format!("无法读取更新包大小：{error}"))?
        .len();
    if length < 22 {
        return Err("更新包不是有效的 ZIP 文件。".to_owned());
    }
    let tail_length = length.min(65_557) as usize;
    let tail_start = length - tail_length as u64;
    file.seek(SeekFrom::Start(tail_start))
        .map_err(|error| format!("无法读取更新包目录：{error}"))?;
    let mut tail = vec![0u8; tail_length];
    file.read_exact(&mut tail)
        .map_err(|error| format!("无法读取更新包目录：{error}"))?;
    let mut eocd_index = None;
    if tail.len() >= 22 {
        for index in (0..=tail.len() - 22).rev() {
            if u32_at(&tail, index) == Some(EOCD_SIGNATURE) {
                let comment_length = u16_at(&tail, index + 20).unwrap_or(0) as usize;
                if index + 22 + comment_length == tail.len() {
                    eocd_index = Some(index);
                    break;
                }
            }
        }
    }
    let Some(index) = eocd_index else {
        return Err("更新包不是有效的 ZIP 文件（缺少中央目录结束记录）。".to_owned());
    };
    let disk_number = u16_at(&tail, index + 4).unwrap_or(0);
    let central_disk = u16_at(&tail, index + 6).unwrap_or(0);
    let entries_on_disk = u16_at(&tail, index + 8).unwrap_or(0);
    let total_entries = u16_at(&tail, index + 10).unwrap_or(0);
    let central_size = u32_at(&tail, index + 12).unwrap_or(0);
    let central_offset = u32_at(&tail, index + 16).unwrap_or(0);
    if disk_number != 0 || central_disk != 0 {
        return Err("不支持分卷 ZIP 更新包。".to_owned());
    }
    if entries_on_disk != total_entries {
        return Err("更新包中央目录条目数不一致。".to_owned());
    }
    if total_entries == u16::MAX || central_size == u32::MAX || central_offset == u32::MAX {
        return Err("不支持 ZIP64 更新包。".to_owned());
    }
    let entries = total_entries as usize;
    if entries > MAXIMUM_ARCHIVE_ENTRIES {
        return Err("更新包条目过多。".to_owned());
    }
    let central_end = (central_offset as u64)
        .checked_add(central_size as u64)
        .ok_or_else(|| "更新包中央目录范围无效。".to_owned())?;
    let eocd_file_offset = tail_start + index as u64;
    if central_end > eocd_file_offset {
        return Err("更新包中央目录范围无效。".to_owned());
    }

    file.seek(SeekFrom::Start(central_offset as u64))
        .map_err(|error| format!("无法读取更新包目录：{error}"))?;
    let mut total_uncompressed = 0u64;
    for _ in 0..entries {
        let mut central = [0u8; 46];
        file.read_exact(&mut central)
            .map_err(|_| "更新包中央目录被截断。".to_owned())?;
        if u32_at(&central, 0) != Some(CENTRAL_SIGNATURE) {
            return Err("更新包中央目录条目标记无效。".to_owned());
        }
        let version_made_by = u16_at(&central, 4).unwrap_or(0);
        let flags = u16_at(&central, 8).unwrap_or(0);
        let method = u16_at(&central, 10).unwrap_or(0);
        let uncompressed_size = u32_at(&central, 24).unwrap_or(0);
        let compressed_size = u32_at(&central, 20).unwrap_or(0);
        let name_length = u16_at(&central, 28).unwrap_or(0) as usize;
        let extra_length = u16_at(&central, 30).unwrap_or(0) as usize;
        let comment_length = u16_at(&central, 32).unwrap_or(0) as usize;
        let start_disk = u16_at(&central, 34).unwrap_or(0);
        let external_attributes = u32_at(&central, 38).unwrap_or(0);
        let local_offset = u32_at(&central, 42).unwrap_or(0);
        if start_disk != 0 {
            return Err("不支持分卷 ZIP 更新包。".to_owned());
        }
        if flags & 0x0001 != 0 || flags & 0x0040 != 0 {
            return Err("更新包包含加密条目，已拒绝解压。".to_owned());
        }
        if method != 0 && method != 8 {
            return Err("更新包包含不支持的压缩算法。".to_owned());
        }
        if uncompressed_size == u32::MAX || compressed_size == u32::MAX || local_offset == u32::MAX
        {
            return Err("不支持 ZIP64 更新包。".to_owned());
        }
        let mut name = vec![0u8; name_length];
        file.read_exact(&mut name)
            .map_err(|_| "更新包条目名称被截断。".to_owned())?;
        if extra_length > 0 || comment_length > 0 {
            file.seek(SeekFrom::Current((extra_length + comment_length) as i64))
                .map_err(|error| format!("无法读取更新包目录：{error}"))?;
        }
        validate_entry_name(&name)?;
        let creator_os = version_made_by >> 8;
        if creator_os == 3 {
            let mode = (external_attributes >> 16) as u16;
            let file_type = mode & 0xF000;
            if file_type == 0xA000 {
                return Err("更新包包含符号链接，已拒绝解压。".to_owned());
            }
            if file_type != 0 && file_type != 0x8000 && file_type != 0x4000 {
                return Err("更新包包含特殊文件类型，已拒绝解压。".to_owned());
            }
        }
        total_uncompressed = total_uncompressed
            .checked_add(uncompressed_size as u64)
            .ok_or_else(|| "更新包解压后超过允许大小。".to_owned())?;
        if total_uncompressed > MAXIMUM_EXTRACTED_BYTES {
            return Err("更新包解压后超过允许大小。".to_owned());
        }

        // 校验本地文件头名称与中央目录一致，避免利用两份名称不一致绕过路径检查。
        let after_central = file
            .stream_position()
            .map_err(|error| format!("无法读取更新包目录：{error}"))?;
        let local_offset = local_offset as u64;
        if local_offset
            .checked_add(30)
            .map(|end| end > length)
            .unwrap_or(true)
        {
            return Err("更新包本地条目越界。".to_owned());
        }
        file.seek(SeekFrom::Start(local_offset))
            .map_err(|error| format!("无法读取更新包条目：{error}"))?;
        let mut local = [0u8; 30];
        file.read_exact(&mut local)
            .map_err(|_| "更新包本地条目被截断。".to_owned())?;
        if u32_at(&local, 0) != Some(LOCAL_SIGNATURE) {
            return Err("更新包本地条目标记无效。".to_owned());
        }
        let local_flags = u16_at(&local, 6).unwrap_or(0);
        if local_flags & 0x0001 != 0 || local_flags & 0x0040 != 0 {
            return Err("更新包包含加密条目，已拒绝解压。".to_owned());
        }
        let local_name_length = u16_at(&local, 26).unwrap_or(0) as usize;
        let local_extra_length = u16_at(&local, 28).unwrap_or(0) as usize;
        if local_name_length != name_length
            || local_offset
                .checked_add(30 + local_name_length as u64 + local_extra_length as u64)
                .map(|end| end > length)
                .unwrap_or(true)
        {
            return Err("更新包本地条目与中央目录不一致。".to_owned());
        }
        let mut local_name = vec![0u8; local_name_length];
        file.read_exact(&mut local_name)
            .map_err(|_| "更新包本地条目名称被截断。".to_owned())?;
        if local_name != name {
            return Err("更新包本地条目名称与中央目录不一致。".to_owned());
        }
        file.seek(SeekFrom::Start(after_central))
            .map_err(|error| format!("无法读取更新包目录：{error}"))?;
    }
    if file.stream_position().unwrap_or(u64::MAX) != central_end {
        return Err("更新包中央目录长度不一致。".to_owned());
    }
    Ok(())
}

fn validate_entry_name(name: &[u8]) -> Result<(), String> {
    if name.is_empty()
        || matches!(name.first(), Some(b'/') | Some(b'\\'))
        || name.contains(&0)
        || name.contains(&b':')
    {
        return Err("更新包包含越界或无效路径。".to_owned());
    }
    for component in name.split(|byte| *byte == b'/' || *byte == b'\\') {
        if component == b".." {
            return Err("更新包包含越界路径。".to_owned());
        }
    }
    Ok(())
}

fn validate_extracted_tree(root: &Path) -> Result<(), String> {
    let mut files = 0usize;
    let mut total = 0u64;
    validate_tree_recursive(root, &mut files, &mut total)?;
    Ok(())
}

fn validate_tree_recursive(
    directory: &Path,
    files: &mut usize,
    total: &mut u64,
) -> Result<(), String> {
    let children =
        fs::read_dir(directory).map_err(|error| format!("无法复核解压后的更新包：{error}"))?;
    for child in children {
        let child = child.map_err(|error| format!("无法复核解压后的更新包：{error}"))?;
        let metadata = fs::symlink_metadata(child.path())
            .map_err(|error| format!("无法复核解压后的更新包：{error}"))?;
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Err("更新包解压产生了符号链接，已拒绝暂存。".to_owned());
        }
        if file_type.is_dir() {
            validate_tree_recursive(&child.path(), files, total)?;
        } else if file_type.is_file() {
            *files += 1;
            *total = total
                .checked_add(metadata.len())
                .ok_or_else(|| "更新包解压后超过允许大小。".to_owned())?;
            if *files > MAXIMUM_ARCHIVE_ENTRIES || *total > MAXIMUM_EXTRACTED_BYTES {
                return Err("更新包解压后超过允许大小或条目数量。".to_owned());
            }
        } else {
            return Err("更新包解压产生了特殊文件，已拒绝暂存。".to_owned());
        }
    }
    Ok(())
}

fn u16_at(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
