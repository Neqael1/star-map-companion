//! Passwords that are long but among the first to be tried: common words, rows of
//! keys and repetitions, and what people add to them.

/// A password needs this many different parts. A common word or a row of keys is
/// one part, and so is each other character.
const PARTS: usize = 6;

/// Shorter pieces of a row are in many ordinary words.
const SHORTEST_ROW: usize = 3;

/// Keys next to each other and other orders that people know, also backwards.
const ROWS: [&str; 16] = [
    "01234567890",
    "abcdefghijklmnopqrstuvwxyz",
    "qwertyuiop",
    "asdfghjkl",
    "zxcvbnm",
    // On German and French keyboards.
    "qwertzuiop",
    "yxcvbnm",
    "azertyuiop",
    "qsdfghjklm",
    "wxcvbn",
    // Up and down.
    "1qaz2wsx3edc4rfv5tgb6yhn7ujm8ik9ol0p",
    "qazwsxedcrfvtgbyhnujmikolp",
    "1q2w3e4r5t6y7u8i9o0p",
    "q1w2e3r4t5y6u7i8o9p0",
    "a1b2c3d4e5f6g7h8i9j0",
    "1a2b3c4d5e6f7g8h9i0j",
];

/// In lower case, and only letters.
const WORDS: [&str; 144] = [
    "access",
    "admin",
    "administrator",
    "alexander",
    "amanda",
    "america",
    "andrea",
    "andrew",
    "angel",
    "anthony",
    "apple",
    "arsenal",
    "ashley",
    "autumn",
    "babygirl",
    "banana",
    "barcelona",
    "baseball",
    "basketball",
    "batman",
    "beautiful",
    "blink",
    "butterfly",
    "changeme",
    "charlie",
    "cheese",
    "chelsea",
    "chocolate",
    "citizen",
    "computer",
    "cookie",
    "corvette",
    "daniel",
    "default",
    "diamond",
    "discord",
    "dragon",
    "eagles",
    "elizabeth",
    "everything",
    "facebook",
    "family",
    "ferrari",
    "fishing",
    "flower",
    "football",
    "forever",
    "freedom",
    "friends",
    "fuckyou",
    "gaming",
    "george",
    "ginger",
    "google",
    "guest",
    "guitar",
    "hannah",
    "harley",
    "heather",
    "hello",
    "hockey",
    "hunter",
    "iloveyou",
    "internet",
    "january",
    "jasmine",
    "jennifer",
    "jessica",
    "jordan",
    "joshua",
    "justin",
    "killer",
    "letmein",
    "linkedin",
    "liverpool",
    "login",
    "london",
    "loveme",
    "lovely",
    "loveyou",
    "maggie",
    "manchester",
    "marina",
    "martin",
    "master",
    "matrix",
    "matthew",
    "mercedes",
    "michael",
    "michelle",
    "minecraft",
    "money",
    "monkey",
    "mustang",
    "naruto",
    "nicole",
    "nothing",
    "orange",
    "passwd",
    "passwort",
    "password",
    "patrick",
    "pepper",
    "pokemon",
    "princess",
    "purple",
    "rainbow",
    "ranger",
    "robert",
    "samantha",
    "samsung",
    "scooter",
    "secret",
    "security",
    "server",
    "shadow",
    "silver",
    "slipknot",
    "soccer",
    "sophie",
    "spiderman",
    "spring",
    "star",
    "starcitizen",
    "starwars",
    "steelers",
    "summer",
    "sunshine",
    "superman",
    "taylor",
    "test",
    "thomas",
    "thunder",
    "tigger",
    "trustno",
    "user",
    "victoria",
    "welcome",
    "whatever",
    "william",
    "winter",
    "wizard",
    "yankees",
    "yellow",
];

/// What people write in the place of a letter.
fn letter(character: char) -> char {
    match character {
        '0' => 'o',
        '1' | '!' => 'i',
        '3' => 'e',
        '4' | '@' => 'a',
        '5' | '$' => 's',
        '7' => 't',
        other => other,
    }
}

/// The digit on the same key of an English keyboard.
fn digit(character: char) -> char {
    match character {
        '!' => '1',
        '@' => '2',
        '#' => '3',
        '$' => '4',
        '%' => '5',
        '^' => '6',
        '&' => '7',
        '*' => '8',
        '(' => '9',
        ')' => '0',
        other => other,
    }
}

/// How much of `text` has a word at its start.
fn word(text: &[char]) -> usize {
    let starts = |word: &&&str| {
        let mut letters = text.iter().map(|character| letter(*character));
        word.chars().all(|wanted| letters.next() == Some(wanted))
    };
    let words = WORDS.iter().filter(starts);
    words.map(|word| word.len()).max().unwrap_or(0)
}

/// How much of `text` is one piece of a row, or one character over and over.
fn row(text: &[char]) -> usize {
    let same = |row: &mut dyn Iterator<Item = char>| {
        let pairs = row.zip(text.iter().map(|character| digit(*character)));
        pairs.take_while(|(one, other)| one == other).count()
    };
    let again = same(&mut std::iter::repeat(digit(text[0])));
    let rows = ROWS.iter().flat_map(|row| {
        (0..row.len()).flat_map(move |start| {
            let on = same(&mut row[start..].chars());
            let back = same(&mut row[..=start].chars().rev());
            [on, back]
        })
    });
    let longest = rows.max().unwrap_or(0).max(again);
    if longest < SHORTEST_ROW { 0 } else { longest }
}

/// Whether there is so little in a password that somebody who knows what people
/// like would soon have it. It is in lower case.
pub fn is_guessable(password: &str) -> bool {
    let text: Vec<char> = password.chars().collect();
    let mut parts = std::collections::BTreeSet::new();
    let mut rest = &text[..];
    while !rest.is_empty() {
        let (part, after) = rest.split_at(word(rest).max(row(rest)).max(1));
        parts.insert(part);
        rest = after;
    }
    parts.len() < PARTS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_many_people_use_is_guessable() {
        for password in [
            "qwerty1234",
            "password1!",
            "1234512345",
            "p@ssw0rd123",
            "password2024",
            "password1987!",
            "passwordpassword",
            "passwort123",
            "1q2w3e4r5t",
            "1qaz2wsx3edc",
            "zaq12wsxcde3",
            "qwertyuiop",
            "poiuytrewq",
            "asdfghjkl;",
            "qwertz123456",
            "azerty1234",
            "0123456789",
            "9876543210",
            "1234567890",
            "12345678910",
            "123456789a",
            "1111122222",
            "abcdefghij",
            "abc123abc123",
            "abcabcabcabc",
            "a1b2c3d4e5",
            "121212121212",
            "asdasdasdasd",
            "iloveyou12",
            "iloveyou!!",
            "letmein123",
            "welcome2026!",
            "admin12345",
            "administrator",
            "football123",
            "starcitizen",
            "starcitizen1",
            "star citizen 1",
            "changeme123",
            "trustno1trustno1",
            "qwerty!@#$",
            "!@#$%^&*()",
            "monkey dragon",
            "test test test",
            "          1",
            "summer2026",
            "dragon1234",
            "hellohello",
        ] {
            assert!(is_guessable(password), "{password}");
        }
    }

    #[test]
    fn other_passwords_are_not() {
        for password in [
            "correct horse battery",
            "she likes tea a lot",
            "x7kp2mq9vl",
            "größe 12, bitte!",
            "my password is long",
            "the summer of my cat",
            "mein hund heißt rex",
            "8392017465",
            "gehtdichnichtsan",
            "пароль для игры",
            "tr0ub4dor&3",
            "hunter shoots ducks",
            "a star above water",
        ] {
            assert!(!is_guessable(password), "{password}");
        }
    }

    #[test]
    fn the_lists_can_match() {
        for word in WORDS {
            assert!(word.bytes().all(|byte| byte.is_ascii_lowercase()), "{word}");
        }
        for row in ROWS {
            assert!(row.is_ascii() && *row == *row.to_lowercase(), "{row}");
        }
    }

    /// The most work there can be. Nobody holds anything meanwhile.
    #[test]
    fn a_long_password_is_looked_at_quickly() {
        let started = std::time::Instant::now();
        assert!(is_guessable(&"qwertyuio".repeat(14)));
        assert!(!is_guessable(&"zx9 pq7 ".repeat(16)));
        assert!(started.elapsed().as_millis() < 500);
    }
}
