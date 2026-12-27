//! 已签名的便携版更新清单及其内容约束。

use serde::Serialize;
use serde_json::Value;

use super::SemanticVersion;

const GITHUB_RELEASE_PATH_PREFIX: &str = "/Paranoid49/Augit/releases/download/";
const MAXIMUM_PACKAGE_SIZE: i64 = 200 * 1024 * 1024;

/// 便携版更新清单。字段名与签名资产中的 camelCase JSON 一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateManifest {
    pub schema: i32,
    pub version: String,
    pub tag: String,
    pub asset: String,
    pub url: String,
    pub size: i64,
    pub sha256: String,
    pub notes_url: Option<String>,
    pub published_at: Option<String>,
}

impl Default for UpdateManifest {
    fn default() -> Self {
        Self {
            schema: 0,
            version: String::new(),
            tag: String::new(),
            asset: String::new(),
            url: String::new(),
            size: 0,
            sha256: String::new(),
            notes_url: None,
            published_at: None,
        }
    }
}

impl UpdateManifest {
    /// 解析 UTF-8 JSON；属性名大小写不敏感，缺失字段沿用旧记录默认值。
    ///
    /// 只做结构解析，不代表内容可信；调用方必须先验证 detached 签名再解析并校验。
    pub fn try_parse(bytes: &[u8]) -> Result<Self, String> {
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| format!("更新清单不是有效 JSON：{error}"))?;
        if value.is_null() {
            return Err("更新清单为空。".to_owned());
        }
        let Some(object) = value.as_object() else {
            return Err("更新清单不是有效 JSON：根节点必须是对象。".to_owned());
        };
        fn property<'a>(
            object: &'a serde_json::Map<String, Value>,
            name: &str,
        ) -> Option<&'a Value> {
            object
                .iter()
                .rev()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        }
        fn required_string(
            object: &serde_json::Map<String, Value>,
            name: &str,
        ) -> Result<String, String> {
            match property(object, name) {
                None => Ok(String::new()),
                Some(Value::String(value)) => Ok(value.clone()),
                Some(_) => Err(format!("更新清单不是有效 JSON：字段 {name} 必须是字符串。")),
            }
        }
        fn optional_string(
            object: &serde_json::Map<String, Value>,
            name: &str,
        ) -> Result<Option<String>, String> {
            match property(object, name) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(value)) => Ok(Some(value.clone())),
                Some(_) => Err(format!(
                    "更新清单不是有效 JSON：字段 {name} 必须是字符串或 null。"
                )),
            }
        }
        fn signed_integer(
            object: &serde_json::Map<String, Value>,
            name: &str,
        ) -> Result<i64, String> {
            match property(object, name) {
                None => Ok(0),
                Some(Value::Number(value)) => value
                    .as_i64()
                    .ok_or_else(|| format!("更新清单不是有效 JSON：字段 {name} 必须是整数。")),
                Some(_) => Err(format!("更新清单不是有效 JSON：字段 {name} 必须是整数。")),
            }
        }

        let schema_value = signed_integer(object, "schema")?;
        let schema = i32::try_from(schema_value)
            .map_err(|_| "更新清单不是有效 JSON：字段 schema 超出整数范围。".to_owned())?;
        Ok(Self {
            schema,
            version: required_string(object, "version")?,
            tag: required_string(object, "tag")?,
            asset: required_string(object, "asset")?,
            url: required_string(object, "url")?,
            size: signed_integer(object, "size")?,
            sha256: required_string(object, "sha256")?,
            notes_url: optional_string(object, "notesUrl")?,
            published_at: optional_string(object, "publishedAt")?,
        })
    }

    /// 校验清单字段与已选择的发布 tag；调用前必须先完成签名验证。
    pub fn validate(&self, expected_tag: &str) -> Result<(), String> {
        if self.schema != 1 {
            return Err(format!("不支持的更新清单版本：{}。", self.schema));
        }
        if SemanticVersion::try_parse(&self.version).is_none() {
            return Err(format!("更新版本号无效：{}。", self.version));
        }
        if self.tag != format!("v{}", self.version) {
            return Err(format!(
                "更新清单 tag 与版本号不一致：{} / {}。",
                self.tag, self.version
            ));
        }
        if self.tag != expected_tag {
            return Err(format!(
                "更新清单 tag 与发布 tag 不一致：{} / {expected_tag}。",
                self.tag
            ));
        }
        if self.size <= 0 || self.size > MAXIMUM_PACKAGE_SIZE {
            return Err(format!("更新包大小超出允许范围：{}。", self.size));
        }
        if !is_sha256(&self.sha256) {
            return Err("更新包 SHA-256 格式无效。".to_owned());
        }
        if self.asset.trim().is_empty()
            || self.asset.contains('/')
            || self.asset.contains('\\')
            || !self.asset.to_ascii_lowercase().ends_with(".zip")
        {
            return Err("更新包文件名无效。".to_owned());
        }
        let Some(path) = github_release_path(&self.url) else {
            return Err("更新包地址不是允许的 GitHub Release HTTPS 地址。".to_owned());
        };
        let suffix = format!("/{}", self.asset);
        let prefix_matches = path
            .get(..GITHUB_RELEASE_PATH_PREFIX.len())
            .map(|prefix| prefix.eq_ignore_ascii_case(GITHUB_RELEASE_PATH_PREFIX))
            .unwrap_or(false);
        let suffix_matches = path
            .len()
            .checked_sub(suffix.len())
            .and_then(|start| path.get(start..))
            .map(|tail| tail.eq_ignore_ascii_case(&suffix))
            .unwrap_or(false);
        if !prefix_matches || !suffix_matches {
            return Err("更新包地址不是允许的 GitHub Release HTTPS 地址。".to_owned());
        }
        Ok(())
    }
}

impl TryFrom<&[u8]> for UpdateManifest {
    type Error = String;

    fn try_from(value: &[u8]) -> Result<Self, Self::Error> {
        Self::try_parse(value)
    }
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// 严格提取 `https://github.com` 下的绝对路径（不含查询串与片段）。
pub(crate) fn github_release_path(url: &str) -> Option<&str> {
    let scheme_end = url.find("://")?;
    if !url[..scheme_end].eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    // 拒绝 userinfo、反斜杠、非默认端口以及其他主机的任何变体。
    let host_matches = authority.eq_ignore_ascii_case("github.com")
        || authority.eq_ignore_ascii_case("github.com:443");
    if !host_matches {
        return None;
    }
    if authority_end == rest.len() || rest.as_bytes()[authority_end] != b'/' {
        return None;
    }
    let path_and_more = &rest[authority_end..];
    let path_end = path_and_more
        .find(['?', '#'])
        .unwrap_or(path_and_more.len());
    let path = &path_and_more[..path_end];
    if path.contains('\\') {
        return None;
    }
    Some(path)
}

pub(crate) fn is_github_release_asset(url: &str) -> bool {
    github_release_path(url)
        .and_then(|path| path.get(..GITHUB_RELEASE_PATH_PREFIX.len()))
        .map(|prefix| prefix.eq_ignore_ascii_case(GITHUB_RELEASE_PATH_PREFIX))
        .unwrap_or(false)
}

/// 发布签名使用的默认公钥；与 `UpdateSignature::verify` 的 SPKI Base64 输入一致。
pub struct UpdateTrust;

impl UpdateTrust {
    pub const PUBLIC_KEY_BASE64: &'static str =
        "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE+XRC/DPqAQoPdK4k15nw0NIuQ/9bCTJi1I0YUw7WWeaNOtlmWbAg0Dusq8CuNinblCjEye59hZdbI1HHD/EP2w==";
}
