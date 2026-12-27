//! 从 GitHub Releases Atom 订阅源选择语义版本最高的发布标签。

use std::sync::OnceLock;

use regex::Regex;

use super::SemanticVersion;

/// 解析 Atom 并返回 `(tag, version)`；没有有效发布条目时返回 `None`。
pub(crate) fn try_read_latest_release(xml: &str) -> Option<(String, SemanticVersion)> {
    let trimmed = xml.trim();
    if !trimmed.contains("<feed")
        || !trimmed.contains("</feed>")
        || !trimmed.contains("http://www.w3.org/2005/Atom")
    {
        return None;
    }
    static ENTRY: OnceLock<Regex> = OnceLock::new();
    static LINK: OnceLock<Regex> = OnceLock::new();
    let entry_pattern = ENTRY.get_or_init(|| {
        Regex::new(r"(?is)<entry(?:\s[^>]*)?>(.*?)</entry\s*>").expect("内置 Atom 条目正则")
    });
    let link_pattern =
        LINK.get_or_init(|| Regex::new(r"(?is)<link\b([^>]*)>").expect("内置 Atom 链接正则"));

    let mut latest: Option<(String, SemanticVersion)> = None;
    for entry in entry_pattern.captures_iter(xml) {
        let Some(body) = entry.get(1).map(|matched| matched.as_str()) else {
            continue;
        };
        for link in link_pattern.captures_iter(body) {
            let Some(attributes) = link.get(1).map(|matched| matched.as_str()) else {
                continue;
            };
            let parsed = parse_attributes(attributes);
            let Some(rel) = parsed
                .iter()
                .find(|(name, _)| name == "rel")
                .map(|(_, value)| value.as_str())
            else {
                continue;
            };
            if rel != "alternate" {
                continue;
            }
            let Some(href) = parsed
                .iter()
                .find(|(name, _)| name == "href")
                .map(|(_, value)| value.as_str())
            else {
                continue;
            };
            if href.trim().is_empty() {
                continue;
            }
            let marker = "/releases/tag/";
            let Some(marker_index) = href.find(marker) else {
                continue;
            };
            let decoded = percent_decode(&href[marker_index + marker.len()..]);
            let candidate_tag = decoded.trim_matches('/');
            let Some(version_text) = candidate_tag.strip_prefix('v') else {
                continue;
            };
            let Some(candidate) = SemanticVersion::try_parse(version_text) else {
                continue;
            };
            let replace = latest
                .as_ref()
                .map(|(_, current)| candidate > *current)
                .unwrap_or(true);
            if replace {
                latest = Some((candidate_tag.to_owned(), candidate));
            }
            // 旧实现只取每个 entry 的第一个 rel=alternate 链接。
            break;
        }
    }
    latest
}

fn parse_attributes(raw: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let mut index = 0usize;
    let bytes = raw.as_bytes();
    while index < bytes.len() {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        let name_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && !matches!(bytes[index], b'=' | b'/' | b'>')
        {
            index += 1;
        }
        if index == name_start {
            index += 1;
            continue;
        }
        let name = raw[name_start..index].to_owned();
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let quote = bytes[index];
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        index += 1;
        let value_start = index;
        while index < bytes.len() && bytes[index] != quote {
            index += 1;
        }
        if index > bytes.len() {
            break;
        }
        let value = decode_xml_entities(&raw[value_start..index]);
        attributes.push((name, value));
        if index < bytes.len() {
            index += 1;
        }
    }
    attributes
}

fn decode_xml_entities(value: &str) -> String {
    if !value.contains('&') {
        return value.to_owned();
    }
    let mut result = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find(';') {
            let entity = &after[..end];
            let replacement = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(character) = replacement {
                result.push(character);
                rest = &after[end + 1..];
                continue;
            }
        }
        result.push('&');
        rest = after;
    }
    result.push_str(rest);
    result
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                decoded.push(((high << 4) | low) as u8);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}
