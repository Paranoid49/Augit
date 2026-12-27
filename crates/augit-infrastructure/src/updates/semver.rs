//! 更新清单与发布标签使用的 SemVer 2.0 子集。
//!
//! 与旧实现一致：三段非负整数、可选预发布标识；构建元数据 `+...` 被忽略且不参与相等/排序。

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

/// 版本号文本不是受支持的语义化版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticVersionError;

impl fmt::Display for SemanticVersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("无效的语义化版本号。")
    }
}

impl std::error::Error for SemanticVersionError {}

/// 可比较、可哈希的语义化版本。
#[derive(Debug, Clone)]
pub struct SemanticVersion {
    major: i32,
    minor: i32,
    patch: i32,
    prerelease: Vec<String>,
}

impl SemanticVersion {
    pub fn major(&self) -> i32 {
        self.major
    }

    pub fn minor(&self) -> i32 {
        self.minor
    }

    pub fn patch(&self) -> i32 {
        self.patch
    }

    pub fn is_prerelease(&self) -> bool {
        !self.prerelease.is_empty()
    }

    pub fn prerelease(&self) -> &[String] {
        &self.prerelease
    }

    /// 解析失败返回 `None`；等价于 `value.parse::<SemanticVersion>().ok()`。
    pub fn try_parse(value: &str) -> Option<Self> {
        let mut text = value.trim();
        if text.is_empty() {
            return None;
        }
        if let Some(build_index) = text.find('+') {
            text = &text[..build_index];
        }
        let (core_text, prerelease_text) = match text.find('-') {
            Some(index) => (&text[..index], Some(&text[index + 1..])),
            None => (text, None),
        };
        let core: Vec<&str> = core_text.split('.').collect();
        if core.len() != 3 {
            return None;
        }
        let major = parse_i32_integer(core[0])?;
        let minor = parse_i32_integer(core[1])?;
        let patch = parse_i32_integer(core[2])?;
        if major < 0 || minor < 0 || patch < 0 {
            return None;
        }

        let prerelease = match prerelease_text {
            None => Vec::new(),
            Some("") => return None,
            Some(value) => {
                let mut identifiers = Vec::new();
                for part in value.split('.') {
                    if part.is_empty()
                        || !part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    {
                        return None;
                    }
                    identifiers.push(part.to_owned());
                }
                identifiers
            }
        };
        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }

    fn compare_prerelease(&self, other: &Self) -> Ordering {
        match (self.is_prerelease(), other.is_prerelease()) {
            (false, false) => return Ordering::Equal,
            (false, true) => return Ordering::Greater,
            (true, false) => return Ordering::Less,
            (true, true) => {}
        }
        let shared = self.prerelease.len().min(other.prerelease.len());
        for index in 0..shared {
            let left = &self.prerelease[index];
            let right = &other.prerelease[index];
            let left_numeric = left.parse::<i64>().ok();
            let right_numeric = right.parse::<i64>().ok();
            let ordering = match (left_numeric, right_numeric) {
                (Some(left), Some(right)) => left.cmp(&right),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => left.as_bytes().cmp(right.as_bytes()),
            };
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        self.prerelease.len().cmp(&other.prerelease.len())
    }
}

impl fmt::Display for SemanticVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.prerelease.is_empty() {
            write!(f, "-{}", self.prerelease.join("."))?;
        }
        Ok(())
    }
}

impl FromStr for SemanticVersion {
    type Err = SemanticVersionError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::try_parse(value).ok_or(SemanticVersionError)
    }
}

impl TryFrom<&str> for SemanticVersion {
    type Error = SemanticVersionError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl PartialEq for SemanticVersion {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for SemanticVersion {}

impl PartialOrd for SemanticVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemanticVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then(self.minor.cmp(&other.minor))
            .then(self.patch.cmp(&other.patch))
            .then_with(|| self.compare_prerelease(other))
    }
}

impl Hash for SemanticVersion {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.major.hash(state);
        self.minor.hash(state);
        self.patch.hash(state);
        self.prerelease.len().hash(state);
        for identifier in &self.prerelease {
            match identifier.parse::<i64>() {
                Ok(numeric) => {
                    0u8.hash(state);
                    numeric.hash(state);
                }
                Err(_) => {
                    1u8.hash(state);
                    identifier.hash(state);
                }
            }
        }
    }
}

/// 复刻旧实现依赖的 `int.TryParse` 整数样式：允许首尾空白与正负号，拒绝溢出。
fn parse_i32_integer(value: &str) -> Option<i32> {
    let value = value.trim();
    let (negative, digits) = match value.as_bytes().first() {
        Some(b'-') => (true, &value[1..]),
        Some(b'+') => (false, &value[1..]),
        _ => (false, value),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let magnitude = digits.parse::<i64>().ok()?;
    let limit = if negative {
        2_147_483_648i64
    } else {
        2_147_483_647i64
    };
    if magnitude > limit {
        return None;
    }
    Some(if negative {
        (-magnitude) as i32
    } else {
        magnitude as i32
    })
}
