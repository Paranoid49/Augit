//! Windows 风格、不区分大小写的自然名称排序。

use std::cmp::Ordering;

/// 文件名自然顺序比较器；目录优先由调用方处理。
pub struct NaturalNameComparer;

impl NaturalNameComparer {
    /// 比较两个名称：数字段按数值排序，文本段不区分大小写，最后以区分大小写的原文打破平局。
    ///
    /// 例如 `file1 < File2 < file10`。前导零不改变数值，但相同数值时较短的写法排在前面。
    /// 数字段按 ASCII 十进制数字识别；文本段使用 Unicode 小写映射，避免依赖进程区域设置。
    pub fn compare(left: &str, right: &str) -> Ordering {
        let mut left_index = 0usize;
        let mut right_index = 0usize;

        while left_index < left.len() && right_index < right.len() {
            let left_char = left[left_index..].chars().next().expect("索引位于字符边界");
            let right_char = right[right_index..]
                .chars()
                .next()
                .expect("索引位于字符边界");

            if left_char.is_ascii_digit() && right_char.is_ascii_digit() {
                let order = compare_numbers(left, &mut left_index, right, &mut right_index);
                if order != Ordering::Equal {
                    return order;
                }
                continue;
            }

            let left_end = text_run_end(left, left_index);
            let right_end = text_run_end(right, right_index);
            let order =
                compare_ignore_case(&left[left_index..left_end], &right[right_index..right_end]);
            if order != Ordering::Equal {
                return order;
            }
            left_index = left_end;
            right_index = right_end;
        }

        let remaining_order = (left.len() - left_index).cmp(&(right.len() - right_index));
        if remaining_order != Ordering::Equal {
            return remaining_order;
        }
        left.cmp(right)
    }
}

fn text_run_end(value: &str, start: usize) -> usize {
    for (offset, character) in value[start..].char_indices() {
        if character.is_ascii_digit() {
            return start + offset;
        }
    }
    value.len()
}

fn compare_numbers(
    left: &str,
    left_index: &mut usize,
    right: &str,
    right_index: &mut usize,
) -> Ordering {
    let left_start = *left_index;
    let right_start = *right_index;
    while *left_index < left.len() && left.as_bytes()[*left_index].is_ascii_digit() {
        *left_index += 1;
    }
    while *right_index < right.len() && right.as_bytes()[*right_index].is_ascii_digit() {
        *right_index += 1;
    }

    let left_run = &left[left_start..*left_index];
    let right_run = &right[right_start..*right_index];
    let left_significant = left_run.trim_start_matches('0');
    let right_significant = right_run.trim_start_matches('0');

    left_significant
        .len()
        .cmp(&right_significant.len())
        .then_with(|| {
            left_significant
                .as_bytes()
                .cmp(right_significant.as_bytes())
        })
        .then_with(|| left_run.len().cmp(&right_run.len()))
}

fn compare_ignore_case(left: &str, right: &str) -> Ordering {
    let mut left_chars = left.chars().flat_map(char::to_lowercase);
    let mut right_chars = right.chars().flat_map(char::to_lowercase);
    loop {
        match (left_chars.next(), right_chars.next()) {
            (Some(left_char), Some(right_char)) => {
                let order = left_char.cmp(&right_char);
                if order != Ordering::Equal {
                    return order;
                }
            }
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (None, None) => return Ordering::Equal,
        }
    }
}
