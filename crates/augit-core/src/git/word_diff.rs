//! 行内词级差异：按 UTF-16 码元返回高亮区间，与网页端字符串索引一致。

use super::diff::GitTextSpan;

const MAXIMUM_TOKENS_PER_LINE: usize = 256;

#[derive(Debug, Clone)]
struct Token {
    start: usize,
    length: usize,
}

/// 查找两段文本中未匹配的词元区间（偏移与长度均为 UTF-16 码元）。
pub fn find_word_changes(old_text: &str, new_text: &str) -> (Vec<GitTextSpan>, Vec<GitTextSpan>) {
    if old_text == new_text {
        return (Vec::new(), Vec::new());
    }
    let old_units: Vec<u16> = old_text.encode_utf16().collect();
    let new_units: Vec<u16> = new_text.encode_utf16().collect();
    let old_tokens = tokenize(&old_units);
    let new_tokens = tokenize(&new_units);
    if old_tokens.len() > MAXIMUM_TOKENS_PER_LINE || new_tokens.len() > MAXIMUM_TOKENS_PER_LINE {
        return find_middle_change(&old_units, &new_units);
    }

    let old_count = old_tokens.len();
    let new_count = new_tokens.len();
    let stride = new_count + 1;
    let mut lengths = vec![0u32; (old_count + 1) * stride];
    let token_eq = |old_index: usize, new_index: usize| {
        let old_slice = &old_units[old_tokens[old_index].start
            ..old_tokens[old_index].start + old_tokens[old_index].length];
        let new_slice = &new_units[new_tokens[new_index].start
            ..new_tokens[new_index].start + new_tokens[new_index].length];
        old_slice == new_slice
    };
    for old_index in (0..old_count).rev() {
        for new_index in (0..new_count).rev() {
            lengths[old_index * stride + new_index] = if token_eq(old_index, new_index) {
                lengths[(old_index + 1) * stride + new_index + 1] + 1
            } else {
                lengths[(old_index + 1) * stride + new_index]
                    .max(lengths[old_index * stride + new_index + 1])
            };
        }
    }

    let mut old_matched = vec![false; old_count];
    let mut new_matched = vec![false; new_count];
    let mut left = 0usize;
    let mut right = 0usize;
    while left < old_count && right < new_count {
        if token_eq(left, right) {
            old_matched[left] = true;
            new_matched[right] = true;
            left += 1;
            right += 1;
        } else if lengths[(left + 1) * stride + right] >= lengths[left * stride + right + 1] {
            left += 1;
        } else {
            right += 1;
        }
    }
    (
        build_spans(&old_tokens, &old_matched),
        build_spans(&new_tokens, &new_matched),
    )
}

fn tokenize(text: &[u16]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < text.len() {
        let start = index;
        let current = text[index];
        if is_whitespace(current) {
            index += 1;
            while index < text.len() && is_whitespace(text[index]) {
                index += 1;
            }
        } else if is_cjk(current) {
            index += 1;
        } else if is_letter_or_digit(current) {
            index += 1;
            while index < text.len()
                && !is_cjk(text[index])
                && (is_letter_or_digit(text[index]) || text[index] == b'_' as u16)
            {
                index += 1;
            }
        } else if (0xD800..=0xDBFF).contains(&current)
            && index + 1 < text.len()
            && (0xDC00..=0xDFFF).contains(&text[index + 1])
        {
            // 代理对视为一个码点，长度按 UTF-16 计为 2。
            index += 2;
        } else {
            index += 1;
        }
        tokens.push(Token {
            start,
            length: index - start,
        });
    }
    tokens
}

fn build_spans(tokens: &[Token], matched: &[bool]) -> Vec<GitTextSpan> {
    let mut spans: Vec<GitTextSpan> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if matched[index] {
            continue;
        }
        if let Some(previous) = spans.last_mut() {
            if previous.start + previous.length == token.start as i32 {
                previous.length += token.length as i32;
                continue;
            }
        }
        spans.push(GitTextSpan::new(token.start as i32, token.length as i32));
    }
    spans
}

fn find_middle_change(old_text: &[u16], new_text: &[u16]) -> (Vec<GitTextSpan>, Vec<GitTextSpan>) {
    let mut prefix = 0usize;
    while prefix < old_text.len() && prefix < new_text.len() && old_text[prefix] == new_text[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < old_text.len().saturating_sub(prefix)
        && suffix < new_text.len().saturating_sub(prefix)
        && old_text[old_text.len() - suffix - 1] == new_text[new_text.len() - suffix - 1]
    {
        suffix += 1;
    }
    let old_length = old_text.len().saturating_sub(prefix + suffix);
    let new_length = new_text.len().saturating_sub(prefix + suffix);
    let old_spans = if old_length == 0 {
        Vec::new()
    } else {
        vec![GitTextSpan::new(prefix as i32, old_length as i32)]
    };
    let new_spans = if new_length == 0 {
        Vec::new()
    } else {
        vec![GitTextSpan::new(prefix as i32, new_length as i32)]
    };
    (old_spans, new_spans)
}

fn is_cjk(value: u16) -> bool {
    (0x3400..=0x4DBF).contains(&value)
        || (0x4E00..=0x9FFF).contains(&value)
        || (0xF900..=0xFAFF).contains(&value)
}

fn decode_unit(unit: u16) -> Option<char> {
    if (0xD800..=0xDFFF).contains(&unit) {
        None
    } else {
        char::from_u32(u32::from(unit))
    }
}

fn is_whitespace(unit: u16) -> bool {
    decode_unit(unit).is_some_and(char::is_whitespace)
}

fn is_letter_or_digit(unit: u16) -> bool {
    decode_unit(unit).is_some_and(char::is_alphanumeric)
}
