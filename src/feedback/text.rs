//! How text in a report is written. The community's server cleans what it is
//! sent by the same rules (`text.rs` there), so a report has to follow them from
//! the start, or what arrives isn't what was shown.

/// Text on one line with up to `limit` characters, without anything that could
/// hide or reorder what is around it.
pub fn short(text: &str, limit: usize) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| is_harmless(*c))
        .collect();
    let words: Vec<_> = text.split(' ').filter(|word| !word.is_empty()).collect();
    let text: String = words.join(" ").chars().take(limit).collect();
    text.trim_end().to_owned()
}

/// Text of more than one line, as it is but for what could hide or reorder it.
pub fn written(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text: String = text.chars().filter(|c| is_harmless(*c)).collect();
    text.trim().to_owned()
}

/// How long the page and the server take a text to be, whichever way they count.
pub fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Cut `text` so that it isn't longer than `limit`.
pub fn cut(text: &str, limit: usize) -> &str {
    let mut left = limit;
    let end = text.char_indices().find(|(_, c)| {
        let fits = left >= c.len_utf16();
        left = left.saturating_sub(c.len_utf16());
        !fits
    });
    text[..end.map_or(text.len(), |(at, _)| at)].trim_end()
}

pub fn is_harmless(c: char) -> bool {
    matches!(c, '\n' | '\t') || !c.is_control() && !is_invisible(c)
}

/// Characters that change the direction of text or take up no space. The
/// joiners U+200C and U+200D stay, because scripts and emoji need them.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_follows_the_rules_of_the_server() {
        // The same examples as in its own tests.
        assert_eq!(short("  Ada \n\t Lovelace\u{0} ", 32), "Ada Lovelace");
        assert_eq!(short("\u{202e}nimda\u{202c}\u{2066}\u{200f}", 32), "nimda");
        assert_eq!(short("a\u{2028}b\u{85}c", 32), "a b c");
        assert_eq!(short(&"é".repeat(40), 32), "é".repeat(32));
        assert_eq!(short("\u{200b}\u{feff}\u{7f}", 32), "");
        assert_eq!(short("👩\u{200d}🚀", 32), "👩\u{200d}🚀");
        assert_eq!(short("ab cd", 3), "ab");
        let text = "\u{1b}[31ma\r\n\n  b\tc\rd\u{202e}\u{0}";
        assert_eq!(written(text), "[31ma\n\n  b\tc\nd");
        assert_eq!(cut("a 🚀b", 3), "a");
        assert_eq!(cut("a 🚀b", 4), "a 🚀");
    }
}
