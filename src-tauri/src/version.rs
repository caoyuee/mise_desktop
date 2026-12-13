//! Tool version comparator ported from `compareToolVersions` /
//! `_VersionToken` in `lib/services/mise_cli_service.dart`.

use std::cmp::Ordering;

/// Numeric or alphabetic token; mirrors Dart `_NumericVersionToken` /
/// `_TextVersionToken` (text is lowercased, numeric < text).
#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionToken {
    Numeric(i64),
    Text(String),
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

/// Port of `_VersionToken.parse`: every run of digits becomes a numeric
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

/// Port of `_remainingTokenWeight`: 0 only when every remaining token is a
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

/// Port of `compareToolVersions`.
pub fn compare_tool_versions(left: &str, right: &str) -> Ordering {
    let left_tokens = parse_tokens(left);
    let right_tokens = parse_tokens(right);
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

    /// Port of `compares segmented tool versions numerically`.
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
}
