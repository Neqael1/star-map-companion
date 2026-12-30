//! Text from outside that ends up on somebody's screen.

/// Keep up to `limit` characters, without anything that could hide or reorder
/// the text around them.
pub fn clean(text: &str, limit: usize) -> String {
    let shown: String = text
        .chars()
        .map(|character| {
            if character.is_whitespace() {
                ' '
            } else {
                character
            }
        })
        .filter(|character| !character.is_control() && !is_invisible(*character))
        .collect();
    let words: Vec<_> = shown.split(' ').filter(|word| !word.is_empty()).collect();
    let cut: String = words.join(" ").chars().take(limit).collect();
    cut.trim_end().to_owned()
}

/// Text of more than one line, as it is but for what could hide or reorder it.
/// All that some program takes for the end of a line is the same one after this.
pub fn clean_lines(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let characters = text.chars();
    let characters = characters.map(|it| if ends_line(it) { '\n' } else { it });
    characters.filter(|it| is_harmless(*it)).collect()
}

/// Whether some program might begin a new line here.
pub fn ends_line(character: char) -> bool {
    matches!(
        character,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// Whether it may stay in text of more than one line.
pub fn is_harmless(character: char) -> bool {
    let is_layout = matches!(character, '\n' | '\t');
    is_layout || !character.is_control() && !ends_line(character) && !is_invisible(character)
}

/// How cleaned text looks, to compare it with other text: without a difference
/// in case, and without what `clean` leaves although it may show nothing.
pub fn look(text: &str) -> String {
    let shown = |character: &char| {
        !matches!(
            character,
            '\u{34f}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{200c}'
                | '\u{200d}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}'
        )
    };
    let text: String = text.chars().filter(shown).collect();
    let words: Vec<_> = text.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// Characters that change the direction of text or take up no space. The
/// joiners U+200C and U+200D stay, because scripts and emoji need them.
fn is_invisible(character: char) -> bool {
    matches!(
        character,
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

pub fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_what_could_mislead() {
        assert_eq!(clean("  Ada \n\t Lovelace\u{0} ", 32), "Ada Lovelace");
        assert_eq!(clean("\u{202e}nimda\u{202c}\u{2066}\u{200f}", 32), "nimda");
        assert_eq!(clean("a\u{2028}b\u{85}c", 32), "a b c");
        assert_eq!(clean(&"é".repeat(40), 32), "é".repeat(32));
        assert_eq!(clean("\u{200b}\u{feff}\u{7f}", 32), "");
        assert_eq!(clean("👩\u{200d}🚀", 32), "👩\u{200d}🚀");
        assert_eq!(clean("ab cd", 3), "ab");
    }

    #[test]
    fn longer_text_keeps_its_layout() {
        let text = "\u{1b}[31ma\r\n\n  b\tc\rd\u{202e}\u{0}";
        assert_eq!(clean_lines(text), "[31ma\n\n  b\tc\nd");
        // Whatever some program takes for the end of a line is one.
        assert_eq!(
            clean_lines("a\u{85}b\u{2028}c\u{2029}d\u{b}e\u{c}f"),
            "a\nb\nc\nd\ne\nf"
        );
    }

    #[test]
    fn text_that_looks_the_same_is_the_same() {
        assert_eq!(look("Own\u{200d}er\u{3164}"), "owner");
        assert_eq!(look("RED \u{2800} Équipe"), "red équipe");
        assert_eq!(look("\u{200c}\u{fe0f} "), "");
        assert_ne!(look("Red Team"), look("Redteam"));
    }

    #[test]
    fn html_is_escaped() {
        assert_eq!(
            escape("<a href=\"x\" id='y'>&"),
            "&lt;a href=&quot;x&quot; id=&#39;y&#39;&gt;&amp;"
        );
    }
}
