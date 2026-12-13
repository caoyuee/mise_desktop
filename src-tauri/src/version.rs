//! Tool version comparator /
//! `_VersionToken`.

use std::cmp::Ordering;

/// Numeric or alphabetic token; mirrors Dart `_NumericVersionToken` /
/// `_TextVersionToken` (text is lowercased, numeric < text).
#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionToken {
    Numeric(i64),
    Text(String),
}

/// Drops a single leading `v`/`V` that is directly followed by a digit
/// (`v1.12.13` == `1.12.13`). Remote catalogs mix bare and `v`-prefixed
/// tags — e.g. flutter ships `v1.12.13+hotfix.9` alongside `3.50.3` — and
/// treating `v` as a text token made it outrank every numeric token, so a
/// years-old build won the "latest version" race (issues #21/#19).
fn strip_version_prefix(input: &str) -> &str {
    let bytes = input.as_bytes();
    if matches!(bytes.first(), Some(b'v') | Some(b'V'))
        && matches!(bytes.get(1), Some(c) if c.is_ascii_digit())
    {
        &input[1..]
    } else {
        input
    }
}

impl VersionToken {
    fn compare(&self, other: &VersionToken) -> Ordering {
        match (self, other) {
            (VersionToken::Numeric(a), VersionToken::Numeric(b)) => a.cmp(b),
            (VersionToken::Numeric(_), VersionToken::Text(_)) => Ordering::Less,
            (VersionToken::Text(_), VersionToken::Numeric(_)) => Ordering::Greater,
            (VersionToken::Text(a), VersionToken::Text(b)) => a.cmp(b),
        }
    }
}

/// Every run of digits becomes a numeric
/// token, every run of ASCII letters a lowercased text token; everything
/// else (`.`, `-`, `+`, ...) is ignored.
fn parse_tokens(input: &str) -> Vec<VersionToken> {
    let mut tokens = Vec::new();
    let mut digits = String::new();
    let mut letters = String::new();

    fn flush(digits: &mut String, letters: &mut String, tokens: &mut Vec<VersionToken>) {
        if !digits.is_empty() {
            // Dart int.tryParse fails on overflow and falls back to a text
            // token; mirror that with i64 (Dart VM ints are 64-bit).
            match digits.parse::<i64>() {
                Ok(value) => tokens.push(VersionToken::Numeric(value)),
                Err(_) => tokens.push(VersionToken::Text(digits.clone())),
            }
            digits.clear();
        }
        if !letters.is_empty() {
            tokens.push(VersionToken::Text(letters.to_lowercase()));
            letters.clear();
        }
    }

    for ch in input.chars() {
        if ch.is_ascii_digit() {
            flush(&mut String::new(), &mut letters, &mut tokens);
            digits.push(ch);
        } else if ch.is_ascii_alphabetic() {
            flush(&mut digits, &mut String::new(), &mut tokens);
            letters.push(ch);
        } else {
            flush(&mut digits, &mut letters, &mut tokens);
        }
    }
    flush(&mut digits, &mut letters, &mut tokens);

    tokens
}

/// 0 only when every remaining token is a
/// numeric zero, else 1.
fn remaining_token_weight(tokens: &[VersionToken], start: usize) -> u8 {
    if tokens[start..]
        .iter()
        .any(|token| !matches!(token, VersionToken::Numeric(0)))
    {
        1
    } else {
        0
    }
}

pub fn compare_tool_versions(left: &str, right: &str) -> Ordering {
    let left_tokens = parse_tokens(strip_version_prefix(left));
    let right_tokens = parse_tokens(strip_version_prefix(right));
    let limit = left_tokens.len().max(right_tokens.len());

    for index in 0..limit {
        if index >= left_tokens.len() {
            return if remaining_token_weight(&right_tokens, index) == 0 {
                Ordering::Equal
            } else {
                Ordering::Less
            };
        }
        if index >= right_tokens.len() {
            return if remaining_token_weight(&left_tokens, index) == 0 {
                Ordering::Equal
            } else {
                Ordering::Greater
            };
        }

        let compared = left_tokens[index].compare(&right_tokens[index]);
        if compared != Ordering::Equal {
            return compared;
        }
    }

    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;
    use Ordering::{Equal, Greater, Less};

    #[test]
    fn compares_segmented_tool_versions_numerically() {
        assert_eq!(
            compare_tool_versions("temurin-21.0.10+7.0.LTS", "21.0.2"),
            Greater
        );
        assert_eq!(compare_tool_versions("3.11.10", "3.11.9"), Greater);
        assert_eq!(compare_tool_versions("20.16.0", "20.16"), Equal);
    }

    #[test]
    fn normalizes_tag_like_versions_by_ignoring_separators() {
        // Separators are ignored (`1-2-3` == `1.2.3`), and trailing
        // non-zero segments still sort after a shorter prefix, exactly
        // like the Dart comparator (`_remainingTokenWeight`).
        assert_eq!(compare_tool_versions("1.2.3", "1-2-3"), Equal);
        assert_eq!(compare_tool_versions("1.0.0", "1.0.0+99"), Less);
        assert_eq!(compare_tool_versions("1.2.0", "1.10.0"), Less);
    }

    #[test]
    fn treats_pre_release_text_tokens_below_numeric_segments() {
        // text token > numeric token, so `1.0.0beta` > `1.0.0`; the alpha
        // ordering then decides between pre-release suffixes.
        assert_eq!(compare_tool_versions("1.0.0beta", "1.0.0"), Greater);
        assert_eq!(compare_tool_versions("1.0.0beta1", "1.0.0beta2"), Less);
    }

    #[test]
    fn strips_leading_v_prefix_so_tagged_builds_lose_the_race() {
        // flutter 的远端目录混着 `v1.12.13+hotfix.9` 与 `3.50.3`;`v` 曾被当
        // 成 text token 排在所有数字段之前,导致远古版本被当成最新(#21/#19)。
        assert_eq!(compare_tool_versions("v1.12.13+hotfix.5", "3.44.8"), Less);
        assert_eq!(
            compare_tool_versions("3.50.3", "v1.12.13+hotfix.9"),
            Greater
        );
        assert_eq!(compare_tool_versions("v1.2.3", "1.2.3"), Equal);
        assert_eq!(compare_tool_versions("V2.0.0", "1.9.9"), Greater);
        // 非 `v+数字` 形态的文本 token 不受影响。
        assert_eq!(compare_tool_versions("1.0.0beta", "1.0.0"), Greater);
    }
}
