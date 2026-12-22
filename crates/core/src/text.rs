//! Validation shared by every human-readable value object.

/// `raw` without surrounding white space, when it holds 1 to `max_chars`
/// characters and none that could break a line, a log or the direction of the
/// surrounding text.
pub(crate) fn clean(raw: &str, max_chars: usize) -> Option<String> {
    let text = raw.trim();
    let valid =
        !text.is_empty() && text.chars().count() <= max_chars && !text.chars().any(is_unsafe);
    valid.then(|| text.to_owned())
}

/// Control characters, line and paragraph separators and the explicit
/// bidirectional controls (they can make a name display as something else).
fn is_unsafe(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surrounding_white_space_is_removed() {
        assert_eq!(clean("  Ana María \t", 20).as_deref(), Some("Ana María"));
    }

    #[test]
    fn the_length_is_counted_in_characters_after_trimming() {
        assert_eq!(clean(" ñññ ", 3).as_deref(), Some("ñññ"));
        assert_eq!(clean("ññññ", 3), None);
        assert_eq!(clean("   ", 3), None);
        assert_eq!(clean("", 3), None);
    }

    #[test]
    fn control_and_direction_characters_are_rejected() {
        for c in [
            '\0', '\n', '\u{7f}', '\u{85}', '\u{2028}', '\u{202e}', '\u{2066}', '\u{2069}',
        ] {
            assert_eq!(clean(&format!("a{c}b"), 10), None, "{c:?}");
        }
        for c in ['-', '\'', '\u{2027}', '\u{202f}', '\u{2065}', '\u{206a}'] {
            assert!(clean(&format!("a{c}b"), 10).is_some(), "{c:?}");
        }
    }
}
