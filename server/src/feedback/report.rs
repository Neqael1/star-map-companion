//! A feedback report: as an app sends it and, once `checked`, as it goes on.
//! Whatever else an app sends is left out.

use std::fmt;

use base64ct::{Base64, Encoding};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::value::RawValue;

use crate::{
    github::Content,
    problem::Problem,
    secrets,
    text::{clean, clean_lines, ends_line, is_harmless},
};

const FORMAT: u32 = 1;
const ID: std::ops::RangeInclusive<usize> = 16..=64;
const WHAT_LIMIT: usize = 4_000;
const EXPECTED_LIMIT: usize = 2_000;
/// For the version, the screen, the ship and the ID of a contract.
const WORD_LIMIT: usize = 100;
const LINE_LIMIT: usize = 200;
const ERROR_LIMIT: usize = 500;
const ERRORS: usize = 20;
const LOG_LINES: usize = 400;
const LOG_SIZE: usize = 200 * 1024;
const MISSION_SIZE: usize = 128 * 1024;
const PLAN_SIZE: usize = 512 * 1024;
/// Lists and objects within each other. A plan has far fewer.
const DEPTH: usize = 32;
const PICTURE_SIZE: usize = 1024 * 1024;

pub const FILE: &str = "report.json";
const PICTURES: [&str; 3] = ["picture.jpg", "picture.png", "picture.webp"];

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mission,
    Cargo,
    Route,
    Community,
    Other,
    Idea,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    Linux,
    Windows,
    Macos,
    Other,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    Computer,
    Phone,
}

#[derive(Deserialize, Serialize)]
pub struct AppFacts {
    pub version: String,
    pub system: System,
    pub device: Device,
    pub browser: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct AppError {
    at: u64,
    text: String,
}

#[derive(Deserialize, Serialize)]
pub struct Log {
    contract: String,
    pub lines: Few<String, LOG_LINES>,
}

#[derive(Deserialize, Serialize)]
pub struct Report {
    format: u32,
    pub id: String,
    pub kind: Kind,
    pub what: String,
    pub expected: Option<String>,
    pub app: AppFacts,
    pub screen: Option<String>,
    pub ship: Option<String>,
    pub fingerprint: Option<String>,
    /// Never read into memory piece by piece: small JSON can take up a hundred
    /// times its size there.
    pub mission: Option<Box<RawValue>>,
    pub plan: Option<Box<RawValue>>,
    #[serde(default)]
    pub errors: Few<AppError, ERRORS>,
    pub log: Option<Log>,
    pub from: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
enum PictureType {
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/webp")]
    Webp,
}

#[derive(Deserialize)]
struct Screenshot {
    #[serde(rename = "type")]
    kind: PictureType,
    data: String,
}

/// What an app sends.
#[derive(Deserialize)]
pub struct NewFeedback {
    report: Report,
    screenshot: Option<Screenshot>,
}

/// A picture with the name of its file.
pub struct Picture {
    pub name: &'static str,
    pub content: Content,
}

/// A list that isn't read any further than it may be long.
#[derive(Serialize)]
#[serde(transparent)]
pub struct Few<T, const MOST: usize>(pub Vec<T>);

impl<T, const MOST: usize> Default for Few<T, MOST> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<'de, T: Deserialize<'de>, const MOST: usize> Deserialize<'de> for Few<T, MOST> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Reader<T, const MOST: usize>(Vec<T>);

        impl<'de, T: Deserialize<'de>, const MOST: usize> Visitor<'de> for Reader<T, MOST> {
            type Value = Few<T, MOST>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                write!(formatter, "a list of at most {MOST}")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                mut self,
                mut list: A,
            ) -> Result<Self::Value, A::Error> {
                while let Some(item) = list.next_element()? {
                    if self.0.len() == MOST {
                        return Err(A::Error::custom("too many"));
                    }
                    self.0.push(item);
                }
                Ok(Few(self.0))
            }
        }

        from.deserialize_seq(Reader(Vec::new()))
    }
}

const TOO_LONG: &str = "Something in this report is too long.";
const NOT_UNDERSTOOD: &str = "The server doesn't understand this report.";

fn require(is_so: bool, problem: &'static str) -> Result<(), Problem> {
    is_so.then_some(()).ok_or(Problem::BadRequest(problem))
}

/// Text on one line that may be missing.
fn line(text: Option<String>, limit: usize) -> Result<Option<String>, Problem> {
    let text = text.map(|text| clean(&text, usize::MAX));
    let text = text.filter(|text| !text.is_empty());
    let fits = text
        .as_ref()
        .is_none_or(|text| text.chars().count() <= limit);
    require(fits, TOO_LONG)?;
    Ok(text)
}

/// Text of several lines, without empty ones around it.
fn lines(text: &str) -> String {
    clean_lines(text).trim().to_owned()
}

impl NewFeedback {
    pub fn checked(self) -> Result<(Report, Option<Picture>), Problem> {
        let report = self.report.checked()?;
        let picture = self.screenshot.map(Screenshot::checked).transpose()?;
        Ok((report, picture))
    }
}

impl Report {
    pub fn checked(mut self) -> Result<Self, Problem> {
        require(
            self.format == FORMAT,
            "This community's server doesn't know this kind of report. Ask its owner to update it.",
        )?;
        // It names a folder, so it can't be anything but these characters.
        let is_id = ID.contains(&self.id.len()) && secrets::is_url_safe(&self.id);
        require(is_id, NOT_UNDERSTOOD)?;

        self.what = lines(&self.what);
        require(
            (1..=WHAT_LIMIT).contains(&self.what.chars().count()),
            "Say what happened in 1 to 4,000 characters.",
        )?;
        self.expected = self.expected.map(|text| lines(&text));
        self.expected = self.expected.filter(|text| !text.is_empty());
        let expected = self.expected.iter().flat_map(|text| text.chars()).count();
        require(
            expected <= EXPECTED_LIMIT,
            "Say what you expected in at most 2,000 characters.",
        )?;

        let version = line(Some(self.app.version), WORD_LIMIT)?;
        self.app.version = version.ok_or(Problem::BadRequest(NOT_UNDERSTOOD))?;
        self.app.browser = line(self.app.browser, LINE_LIMIT)?;
        self.screen = line(self.screen, WORD_LIMIT)?;
        self.ship = line(self.ship, WORD_LIMIT)?;
        self.fingerprint = line(self.fingerprint, LINE_LIMIT)?;
        self.from = line(self.from, WORD_LIMIT)?;
        self.mission = object(self.mission, MISSION_SIZE)?;
        self.plan = object(self.plan, PLAN_SIZE)?;
        for error in &mut self.errors.0 {
            error.text = lines(&error.text);
            require(error.text.chars().count() <= ERROR_LIMIT, TOO_LONG)?;
        }
        if let Some(log) = &mut self.log {
            let contract = line(Some(std::mem::take(&mut log.contract)), WORD_LIMIT)?;
            log.contract = contract.ok_or(Problem::BadRequest(NOT_UNDERSTOOD))?;
            let size: usize = log.lines.0.iter().map(String::len).sum();
            require(size <= LOG_SIZE, "The part of the game's log is too long.")?;
            for line in &mut log.lines.0 {
                // Spaces stay as they are, or the app might read something else.
                *line = clean_lines(line).replace('\n', " ");
            }
        }
        Ok(self)
    }

    pub fn content(&self) -> Content {
        let json = serde_json::to_vec_pretty(self).expect("a report is always JSON");
        Content::new(&json)
    }
}

/// JSON with an object in it, without what could mislead whoever reads it.
fn object(json: Option<Box<RawValue>>, limit: usize) -> Result<Option<Box<RawValue>>, Problem> {
    let Some(json) = json else {
        return Ok(None);
    };
    let json = json.get();
    require(json.len() <= limit, TOO_LONG)?;
    let kept = json.starts_with('{').then(|| clean_json(json)).flatten();
    // Read again, so that a mistake in here can never make the file unreadable.
    let kept = kept.and_then(|json| RawValue::from_string(json).ok());
    kept.map(Some).ok_or(Problem::BadRequest(NOT_UNDERSTOOD))
}

/// Take invisible characters out of JSON that is known to be right, whether they
/// are written as themselves or as `\u` and a number. Nothing if there are too
/// many lists and objects within each other.
fn clean_json(json: &str) -> Option<String> {
    let mut kept = String::with_capacity(json.len());
    let mut characters = json.chars();
    let (mut depth, mut in_text) = (0usize, false);
    while let Some(character) = characters.next() {
        match character {
            '"' => in_text = !in_text,
            '{' | '[' if !in_text => {
                depth += 1;
                if depth > DEPTH {
                    return None;
                }
            }
            '}' | ']' if !in_text => depth -= 1,
            // Only within text.
            '\\' => {
                let escaped = characters.next()?;
                if escaped != 'u' {
                    kept.extend(['\\', escaped]);
                    continue;
                }
                let first = four_digits(&mut characters)?;
                let decoded = if (0xd800..0xdc00).contains(&first) {
                    let mut ahead = characters.clone();
                    let is_pair = ahead.next() == Some('\\') && ahead.next() == Some('u');
                    let second = is_pair.then(|| four_digits(&mut ahead)).flatten();
                    let second = second.filter(|it| (0xdc00..0xe000).contains(it));
                    if second.is_some() {
                        characters = ahead;
                    }
                    second.map(|it| 0x10000 + ((first - 0xd800) << 10) + (it - 0xdc00))
                } else {
                    Some(first)
                };
                // Half a pair is no character.
                let decoded = decoded
                    .and_then(char::from_u32)
                    .map(|it| if ends_line(it) { '\n' } else { it })
                    .filter(|it| is_harmless(*it));
                match decoded {
                    Some(it @ ('"' | '\\')) => kept.extend(['\\', it]),
                    Some('\n') => kept.push_str("\\n"),
                    Some('\t') => kept.push_str("\\t"),
                    Some(it) => kept.push(it),
                    None => {}
                }
                continue;
            }
            // As themselves these are only possible within text.
            _ if ends_line(character) && !matches!(character, '\n' | '\r') => {
                kept.push_str("\\n");
                continue;
            }
            _ => {}
        }
        // Between texts there may be line ends of any kind.
        if is_harmless(character) || character == '\r' {
            kept.push(character);
        }
    }
    Some(kept)
}

fn four_digits(characters: &mut std::str::Chars) -> Option<u32> {
    (0..4).try_fold(0, |number, _| {
        Some(number << 4 | characters.next()?.to_digit(16)?)
    })
}

impl PictureType {
    /// Whether a file begins like this kind of picture.
    fn fits(self, bytes: &[u8]) -> bool {
        match self {
            Self::Jpeg => bytes.starts_with(b"\xff\xd8\xff"),
            Self::Png => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            Self::Webp => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        }
    }
}

impl Screenshot {
    fn checked(self) -> Result<Picture, Problem> {
        let most = PICTURE_SIZE.div_ceil(3) * 4;
        let too_large = "The picture is too large. It can have 1 MB.";
        require(self.data.len() <= most, too_large)?;
        let wrong = "The picture must be a JPEG, PNG or WebP file.";
        // Refuses whatever GitHub might read in another way.
        let bytes = Base64::decode_vec(&self.data).map_err(|_| Problem::BadRequest(wrong))?;
        require(bytes.len() <= PICTURE_SIZE, too_large)?;
        require(self.kind.fits(&bytes), wrong)?;
        Ok(Picture {
            name: PICTURES[self.kind as usize],
            content: Content::encoded(&bytes, self.data),
        })
    }
}

/// Whether a file in the folder of a report is its picture.
pub fn is_picture(name: &str) -> bool {
    PICTURES.contains(&name)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn sent() -> Value {
        json!({
            "format": 1, "id": "abcdefghijklmnop", "kind": "mission", "what": "It broke",
            "expected": null,
            "app": { "version": "0.12.0", "system": "linux", "device": "computer",
                     "browser": "Firefox" },
            "screen": "plan", "ship": null, "fingerprint": null, "mission": null, "plan": null,
            "errors": [], "log": null, "from": null,
        })
    }

    fn with(path: &str, value: Value) -> Value {
        let mut report = sent();
        *report.pointer_mut(path).unwrap() = value;
        report
    }

    /// What is kept of a report, or the code of what is wrong with it.
    fn check(report: Value) -> Result<Value, &'static str> {
        // As text, because that is how it comes.
        let report: Result<Report, _> = serde_json::from_str(&report.to_string());
        let checked = report.map_err(|_| "unreadable")?.checked();
        let checked = checked.map_err(|problem| problem.describe().1)?;
        Ok(serde_json::from_slice(&serde_json::to_vec(&checked).unwrap()).unwrap())
    }

    #[test]
    fn a_report_stays_as_it_is_without_what_isnt_known() {
        assert_eq!(check(sent()), Ok(sent()));
        let mut more = with("/app/browser", json!("Fire\u{202e}fox\n 1"));
        more["balance"] = json!(5);
        more["app"]["path"] = json!("/home/ada");
        assert_eq!(check(more), Ok(with("/app/browser", json!("Firefox 1"))));

        let full = json!({
            "format": 1, "id": "-_".repeat(32), "kind": "idea", "what": "a\n\n\tb",
            "expected": "c", "ship": "Hull C", "fingerprint": "mission/x/y", "from": "Ada",
            "app": { "version": "1", "system": "macos", "device": "phone", "browser": null },
            "screen": "s".repeat(40),
            "mission": { "id": "m", "stops": [{ "n": 1.50, "e": [] }] }, "plan": {},
            "errors": [{ "at": 1, "text": "x\ny" }],
            "log": { "contract": "c-1", "lines": ["<2026>  a\tb  ", ""] },
        });
        assert_eq!(check(full.clone()), Ok(full));
    }

    #[test]
    fn everything_has_a_limit() {
        let object = |size: usize| json!({ "a": "b".repeat(size) });
        let nested = |depth: usize| {
            let json = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            json!({ "a": serde_json::from_str::<Value>(&json).unwrap() })
        };
        let error = |size: usize| json!({ "at": 1, "text": "é".repeat(size) });
        let log = |lines: Vec<String>| json!({ "contract": "c", "lines": lines });
        for (path, fits, too_much) in [
            ("/id", json!("a".repeat(64)), json!("a".repeat(65))),
            ("/id", json!("a".repeat(16)), json!("a".repeat(15))),
            ("/what", json!("é".repeat(4000)), json!("é".repeat(4001))),
            ("/what", json!(" a "), json!(" \n\u{200b}")),
            (
                "/expected",
                json!("é".repeat(2000)),
                json!("é".repeat(2001)),
            ),
            (
                "/app/browser",
                json!("é".repeat(200)),
                json!("é".repeat(201)),
            ),
            ("/app/version", json!("1"), json!("")),
            (
                "/fingerprint",
                json!("é".repeat(200)),
                json!("é".repeat(201)),
            ),
            ("/ship", json!("é".repeat(100)), json!("é".repeat(101))),
            ("/mission", object(100_000), object(MISSION_SIZE)),
            ("/plan", object(500_000), object(PLAN_SIZE)),
            ("/plan", nested(DEPTH - 1), nested(DEPTH)),
            ("/errors", json!(vec![error(500); 20]), json!([error(501)])),
            (
                "/log",
                log(vec!["x".repeat(512); 400]),
                log(vec!["x".repeat(513); 400]),
            ),
        ] {
            assert!(check(with(path, fits)).is_ok(), "{path}");
            assert_eq!(check(with(path, too_much)), Err("bad_request"), "{path}");
        }
        for (path, wrong) in [
            ("/format", json!(2)),
            ("/id", json!("../../../../etc/pas")),
            ("/id", json!("aaaaaaaaaaaaaaaa/b")),
            ("/id", json!("aaaaaaaaaaaaaaaa.")),
            ("/id", json!("éééééééééééééééé")),
            ("/plan", json!([])),
            ("/plan", json!("text")),
        ] {
            assert_eq!(check(with(path, wrong)), Err("bad_request"), "{path}");
        }
        for (path, wrong) in [
            ("/kind", json!("../idea")),
            ("/app/system", json!("beos")),
            ("/errors", json!(vec![error(1); 21])),
            ("/log", log(vec![String::new(); 401])),
        ] {
            assert_eq!(check(with(path, wrong)), Err("unreadable"), "{path}");
        }
    }

    #[test]
    fn json_loses_what_could_mislead_and_nothing_else() {
        let clean = |json: &str| clean_json(json).unwrap();
        for same in [
            r#"{"a":[1,-2.50e3,true,null,"b\\\"\/\n"],"é👩":{"[{":"}]"}}"#,
            "{ \"a\" :\r\n\t1 }",
        ] {
            assert_eq!(clean(same), same);
        }
        for (json, kept) in [
            ("{\"a\u{202e}\":\"\u{feff}b\u{7f}\"}", r#"{"a":"b"}"#),
            (
                r#"{"a\u202E":"\u0000b\u001b[31m\u009b"}"#,
                r#"{"a":"b[31m"}"#,
            ),
            // Letters and signs written as numbers stay what they are.
            (
                r#""\u0041\u0022\u005c\u000a\u0009\u00e9""#,
                r#""A\"\\\n\té""#,
            ),
            (r#""\ud83d\ude80\udb40\udc41""#, r#""🚀""#),
            (r#""a\ud83db\ude80c\ud83d\u0041""#, r#""abcA""#),
            (r#""\\u0000""#, r#""\\u0000""#),
            // Whatever some program takes for the end of a line is one.
            ("\"a\u{2028}b\u{2029}c\u{85}d\"", r#""a\nb\nc\nd""#),
            (r#""a\u2028b\u2029c\u0085d\r""#, r#""a\nb\nc\nd\r""#),
        ] {
            assert_eq!(clean(json), kept);
            serde_json::from_str::<Value>(kept).unwrap();
        }
    }

    #[test]
    fn a_picture_is_what_it_says_it_is() {
        let check = |kind: &str, bytes: &[u8]| {
            let sent = json!({ "type": kind, "data": Base64::encode_string(bytes) });
            let screenshot: Screenshot = serde_json::from_value(sent).unwrap();
            screenshot.checked().map(|picture| picture.name)
        };
        let jpeg = b"\xff\xd8\xff\xe0 and so on";
        let png = b"\x89PNG\r\n\x1a\n and so on";
        let webp = b"RIFF\x04\0\0\0WEBPVP8 ";
        for (kind, bytes, name) in [
            ("image/jpeg", &jpeg[..], "picture.jpg"),
            ("image/png", png, "picture.png"),
            ("image/webp", webp, "picture.webp"),
        ] {
            assert_eq!(check(kind, bytes), Ok(name));
            for other in ["image/jpeg", "image/png", "image/webp"] {
                assert_eq!(check(other, bytes).is_ok(), other == kind);
            }
            for wrong in [&b""[..], b"<svg>", b"GIF89a", b"<html>", &bytes[..2]] {
                assert!(check(kind, wrong).is_err());
            }
        }
        let sized = |size: usize| [&jpeg[..], &vec![0; size - jpeg.len()]].concat();
        assert!(check("image/jpeg", &sized(PICTURE_SIZE)).is_ok());
        assert!(check("image/jpeg", &sized(PICTURE_SIZE + 1)).is_err());

        for wrong in ["image/svg+xml", "image/gif", "../x", "text/html"] {
            let sent = json!({ "type": wrong, "data": "" });
            assert!(serde_json::from_value::<Screenshot>(sent).is_err());
        }
        // Base64 that others could read differently.
        for data in [
            "/9j/4A",
            "/9j/\n4A==",
            "_9j_4A==",
            "/9j/4A==/9j/",
            "/9j/4B==",
        ] {
            let kind = PictureType::Jpeg;
            let data = data.into();
            assert!(Screenshot { kind, data }.checked().is_err());
        }
    }
}
