//! Token estimation and UTF-8 safe token-window pagination.

use std::fmt::Write as _;

/// Average characters per token used for fast, deterministic token budgets.
pub const CHARS_PER_TOKEN: usize = 4;

/// Result of slicing rendered output to a token window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenPage {
    /// Text slice for the requested token window.
    pub text: String,
    /// Starting token index (0-based).
    pub start_token: usize,
    /// Exclusive ending token index.
    pub end_token: usize,
    /// Total estimated tokens in the full rendered output.
    pub total_tokens: usize,
    /// Next token offset when more output remains.
    pub next_offset: Option<usize>,
    /// True when the returned text is a strict subset of the full output.
    pub truncated: bool,
}

impl TokenPage {
    /// Append the standard truncation footer when output was paginated.
    pub fn format_with_footer(&self) -> String {
        if !self.truncated {
            return self.text.clone();
        }
        let mut out = self.text.clone();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        let _ = write!(
            out,
            "[truncated: showing tokens {}-{} of {}]",
            self.start_token, self.end_token, self.total_tokens
        );
        out
    }
}

/// Estimate the token count of `text` using a deterministic 4-characters-per-token rule.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(CHARS_PER_TOKEN)
}

/// Slice `text` to the token window `[offset, offset + limit)` on valid UTF-8 boundaries.
pub fn paginate_tokens(text: &str, offset: usize, limit: Option<usize>) -> TokenPage {
    let total_tokens = estimate_tokens(text);
    if total_tokens == 0 {
        return TokenPage {
            text: String::new(),
            start_token: 0,
            end_token: 0,
            total_tokens: 0,
            next_offset: None,
            truncated: false,
        };
    }

    if offset >= total_tokens {
        return TokenPage {
            text: String::new(),
            start_token: total_tokens,
            end_token: total_tokens,
            total_tokens,
            next_offset: None,
            truncated: offset > 0,
        };
    }

    let end_token = match limit {
        Some(lim) => offset.saturating_add(lim).min(total_tokens),
        None => total_tokens,
    };

    let start_char = offset.saturating_mul(CHARS_PER_TOKEN);
    let end_char = end_token.saturating_mul(CHARS_PER_TOKEN);
    let slice = slice_chars(text, start_char, end_char);

    let next_offset = if end_token > offset && end_token < total_tokens {
        Some(end_token)
    } else {
        None
    };
    let truncated = offset > 0 || end_token < total_tokens;

    TokenPage {
        text: slice.to_owned(),
        start_token: offset,
        end_token,
        total_tokens,
        next_offset,
        truncated,
    }
}

fn slice_chars(text: &str, start_char: usize, end_char: usize) -> &str {
    if start_char >= end_char {
        return "";
    }

    let mut start_byte = text.len();
    let mut end_byte = text.len();

    for (char_idx, (byte_idx, _)) in text.char_indices().enumerate() {
        if char_idx == start_char {
            start_byte = byte_idx;
        }
        if char_idx == end_char {
            end_byte = byte_idx;
            break;
        }
    }

    if start_byte >= end_byte {
        return "";
    }

    &text[start_byte..end_byte]
}

#[cfg(test)]
mod tests {
    use super::{estimate_tokens, paginate_tokens};

    #[test]
    fn estimates_tokens_deterministically() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("a"), 1);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("héllo"), 2);
    }

    #[test]
    fn paginates_and_formats_truncation_footer() {
        let text = "aaaabbbbccccdddd"; // 16 chars = 4 tokens
        let page1 = paginate_tokens(text, 0, Some(2));
        assert_eq!(page1.text, "aaaabbbb");
        assert_eq!(page1.start_token, 0);
        assert_eq!(page1.end_token, 2);
        assert_eq!(page1.total_tokens, 4);
        assert_eq!(page1.next_offset, Some(2));
        assert!(page1.truncated);
        assert_eq!(
            page1.format_with_footer(),
            "aaaabbbb\n[truncated: showing tokens 0-2 of 4]"
        );

        let page2 = paginate_tokens(text, 2, Some(2));
        assert_eq!(page2.text, "ccccdddd");
        assert_eq!(page2.next_offset, None);
        assert!(page2.truncated);
        assert_eq!(
            page2.format_with_footer(),
            "ccccdddd\n[truncated: showing tokens 2-4 of 4]"
        );

        let full = paginate_tokens(text, 0, Some(10));
        assert_eq!(full.text, text);
        assert!(!full.truncated);
        assert_eq!(full.next_offset, None);
        assert_eq!(full.format_with_footer(), text);
    }

    #[test]
    fn paginates_multibyte_utf8_without_panicking() {
        let text = "🦀🔥✨🚀🎉🌟🎯💡"; // 8 chars = 2 tokens
        let page = paginate_tokens(text, 0, Some(1));
        assert_eq!(page.text, "🦀🔥✨🚀");
        assert_eq!(page.next_offset, Some(1));

        let tail = paginate_tokens(text, 1, Some(1));
        assert_eq!(tail.text, "🎉🌟🎯💡");
        assert_eq!(tail.next_offset, None);
    }

    #[test]
    fn zero_token_limit_does_not_emit_non_advancing_next_offset() {
        let page = paginate_tokens("hello world", 0, Some(0));
        assert_eq!(page.text, "");
        assert_eq!(page.start_token, 0);
        assert_eq!(page.end_token, 0);
        assert!(page.truncated);
        assert_eq!(page.next_offset, None);
    }
}
