//! Git 版本解析与最低版本判断。

use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Git 可执行文件报告的三段版本号。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GitVersion {
    pub major: i32,
    pub minor: i32,
    pub patch: i32,
}

impl GitVersion {
    /// 整个 Git 模块要求的最低版本：Git for Windows 2.40。
    pub const MINIMUM_SUPPORTED: GitVersion = GitVersion {
        major: 2,
        minor: 40,
        patch: 0,
    };

    pub const fn new(major: i32, minor: i32, patch: i32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    pub fn is_supported(self) -> bool {
        self >= Self::MINIMUM_SUPPORTED
    }

    /// 解析 `git --version` 输出；忽略 `git version ` 后的发行后缀。
    ///
    /// 只接受三条十进制数字段，任一整段溢出 `i32` 都视为无效。
    pub fn try_parse(version_output: &str) -> Option<Self> {
        let text = version_output.trim();
        if text.is_empty() {
            return None;
        }
        let prefix = "git version ";
        if text.len() < prefix.len()
            || !text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
        {
            return None;
        }
        let mut rest = &text[prefix.len()..];
        let mut components = [0i32; 3];
        for (index, component) in components.iter_mut().enumerate() {
            let digit_count = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digit_count == 0 {
                return None;
            }
            let mut value: i32 = 0;
            for byte in &rest.as_bytes()[..digit_count] {
                value = value.checked_mul(10)?.checked_add(i32::from(byte - b'0'))?;
            }
            *component = value;
            rest = &rest[digit_count..];
            if index < 2 {
                rest = rest.strip_prefix('.')?;
            }
        }
        Some(Self::new(components[0], components[1], components[2]))
    }
}

impl PartialOrd for GitVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GitVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
    }
}

impl fmt::Display for GitVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}
