//! What must not be in a report, and how it is taken out of text.
//!
//! Lines of the game's log are made anew from the few things in them that are
//! allowed, see `excerpt`, and the names found here are only a second check on
//! those. The app's own errors can say anything, so for them this has to know
//! what gives somebody away: names, paths, addresses, codes and amounts.
use std::collections::BTreeSet;

const NAME: &str = "[name]";
const NUMBER: &str = "[number]";
const PATH: &str = "[path]";
const ADDRESS: &str = "[address]";
const CODE: &str = "[code]";
const COMMUNITY: &str = "[community]";
const TITLE: &str = "[title]";

/// What the game writes where a player's name would be.
const NOBODY: [&str; 9] = [
    "unavailable",
    "invalid",
    "unknown",
    "none",
    "null",
    "player",
    "local",
    "default",
    "true",
];
/// What else the game writes in the form of a player with a number. Taken for
/// names, these would cost a report its lines about any "Gateway".
const THINGS: [&str; 9] = [
    "user",
    "client",
    "gateway",
    "atc",
    "vehicle",
    "entity",
    "locationid",
    "vehicleentityid",
    "elevator",
];
/// Names of accounts on a computer that say nothing about anybody.
const ANYBODY: [&str; 8] = [
    "user",
    "admin",
    "administrator",
    "root",
    "home",
    "player",
    "owner",
    "runner",
];
/// Endings of names of files, which look like those of addresses.
const FILES: [&str; 14] = [
    "js", "mjs", "json", "log", "rs", "css", "html", "glb", "cfg", "exe", "p4k", "txt", "toml",
    "png",
];
/// Endings of addresses that nothing in the app's own code is called.
const DOMAINS: [&str; 34] = [
    "com", "net", "org", "io", "gg", "dev", "app", "xyz", "example", "invalid", "local", "lan",
    "eu", "de", "uk", "us", "ca", "au", "nz", "fr", "nl", "be", "ch", "se", "pl", "it", "es", "ru",
    "br", "jp", "space", "online", "site", "cloud",
];

/// Who is known to this computer: players from the game's log, and members of
/// the community. Everything is in lower case.
#[derive(Default)]
pub struct Words {
    names: BTreeSet<String>,
    numbers: BTreeSet<String>,
    /// Only for text that isn't from the game's log.
    others: BTreeSet<String>,
    community: BTreeSet<String>,
    secrets: BTreeSet<String>,
    titles: BTreeSet<String>,
}

/// What the app knows of the community the player is signed in to.
#[derive(Default)]
pub struct Community {
    pub names: Vec<String>,
    /// Its address, and the code of the player's party.
    pub secrets: Vec<String>,
    pub members: Vec<String>,
    /// What members call their hauls.
    pub titles: Vec<String>,
}

fn is_handle(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Every place in `text` right after `mark`.
fn after<'a>(text: &'a str, mark: &'a str) -> impl Iterator<Item = &'a str> {
    text.match_indices(mark)
        .map(move |(at, _)| &text[at + mark.len()..])
}

fn token(text: &str) -> &str {
    let end = text.find(|c| !is_handle(c)).unwrap_or(text.len());
    &text[..end]
}

/// The number in brackets that the game writes behind a name.
fn number_behind(text: &str) -> Option<&str> {
    let text = text.strip_prefix('\'').unwrap_or(text);
    let text = text.strip_prefix(']').unwrap_or(text);
    let number = text.trim_start_matches(' ').strip_prefix('[')?;
    let number = &number[..number.find(']')?];
    is_number(number).then_some(number)
}

fn is_number(text: &str) -> bool {
    text.len() >= 4 && text.bytes().all(|b| b.is_ascii_digit())
}

impl Words {
    /// Find out who appears in the game's log.
    pub fn read(&mut self, log: &str) {
        // Every form in which the game writes the names of players.
        for mark in [
            "Player[",
            "Player [",
            "andle[",
            "nickname=\"",
            "nickname: ",
            "with user [",
            "CommunicationFinished[",
            "AddPlayer - ",
            "RemovePlayer - ",
        ] {
            for rest in after(log, mark) {
                self.add_player(rest, false);
            }
        }
        for mark in ["Player: ", "for '", "for ", "Kill: '", "killed by '"] {
            for rest in after(log, mark) {
                self.add_player(rest, true);
            }
        }
        for rest in after(log, " - name ") {
            if rest[token(rest).len()..].starts_with(" - state") {
                self.add_player(rest, false);
            }
        }
        for mark in [
            "playerGEID=",
            "geid ",
            "geid:",
            "accountId ",
            "PlayerId[",
            "ownerId[",
            "player_id ",
        ] {
            for rest in after(log, mark) {
                self.add_number(token(rest));
            }
        }
        // The channel of a ship has its owner's name.
        for rest in after(log, "channel '") {
            let line = rest.lines().next().unwrap_or_default();
            if let Some((channel, _)) = line.rsplit_once('\'')
                && let Some((_, owner)) = channel.rsplit_once(" : ")
            {
                self.add_name(owner);
            }
        }
        for mark in [" has joined the ", " has left the ", " is now party leader"] {
            for (at, _) in log.match_indices(mark) {
                let line = log[..at].rsplit('\n').next().unwrap_or_default();
                let name = line.rsplit_once("Z> ").map_or(line, |(_, name)| name);
                self.add_name(name.rsplit('"').next().unwrap_or(name));
            }
        }
    }

    fn add_player(&mut self, rest: &str, needs_number: bool) {
        let name = token(rest);
        if is_number(name) {
            self.add_number(name);
            return;
        }
        let number = number_behind(&rest[name.len()..]);
        if let Some(number) = number {
            self.add_number(number);
        }
        let is_thing = needs_number && THINGS.contains(&&*name.to_lowercase());
        if !is_thing && (number.is_some() || !needs_number) {
            self.add_name(name);
        }
    }

    fn add_name(&mut self, name: &str) {
        let name = name.trim().to_lowercase();
        let length = name.chars().count();
        if (3..=60).contains(&length) && !NOBODY.contains(&&*name) && !is_number(&name) {
            self.names.insert(name);
        }
    }

    fn add_number(&mut self, number: &str) {
        if is_number(number) && number.bytes().any(|b| b != b'0') {
            self.numbers.insert(number.to_owned());
        }
    }

    pub fn add_community(&mut self, community: Community) {
        let known = |text: String| {
            let text = text.trim().to_lowercase();
            (text.chars().count() >= 3).then_some(text)
        };
        self.community
            .extend(community.names.into_iter().filter_map(known));
        // A shorter one is hardly more than "Haul", which says nothing.
        let titles = community.titles.into_iter().filter_map(known);
        self.titles
            .extend(titles.filter(|title| title.chars().count() >= 8));
        self.secrets
            .extend(community.secrets.into_iter().filter_map(known));
        // Short names only count where they stand alone.
        let members = community.members.iter();
        let members = members.map(|name| name.trim().to_lowercase());
        self.others
            .extend(members.filter(|name| name.chars().count() >= 2 && name != "unnamed player"));
    }

    /// Take the name of the account on this computer from its home folder and
    /// from what the system calls it.
    pub fn add_system(&mut self, names: impl IntoIterator<Item = String>) {
        let names = names.into_iter().map(|name| name.trim().to_lowercase());
        let telling = |name: &String| name.chars().count() >= 3 && !ANYBODY.contains(&&**name);
        self.others.extend(names.filter(telling));
    }

    /// Whether somebody from the game's log is anywhere in `text`.
    pub fn names_somebody(&self, text: &str) -> bool {
        let lower = text.to_lowercase();
        let runs = || text.split(|c: char| !c.is_ascii_digit());
        self.names.iter().any(|name| lower.contains(&**name))
            || (!self.numbers.is_empty() && runs().any(|run| self.numbers.contains(run)))
    }

    /// Text of a plan, without anybody who is known.
    pub fn clean(&self, text: &str) -> String {
        let mut text = self.without_secrets(text);
        for word in &self.community {
            text = replace(&text, word, COMMUNITY);
        }
        for word in self.names.iter().chain(&self.others) {
            text = replace(&text, word, NAME);
        }
        let mut cleaned = String::new();
        for run in text.split_inclusive(|c: char| !c.is_ascii_digit()) {
            let digits = run.trim_end_matches(|c: char| !c.is_ascii_digit());
            if self.numbers.contains(digits) {
                cleaned.push_str(NUMBER);
                cleaned.push_str(&run[digits.len()..]);
            } else {
                cleaned.push_str(run);
            }
        }
        cleaned
    }

    /// What the player writes is theirs, so only what must never leave the
    /// computer is taken out: the community's address, codes and invites, and
    /// the name of the account on this computer in a path.
    pub fn clean_own(&self, text: &str) -> String {
        let mut lines = text.split('\n').map(|line| {
            let line = without_home(line);
            let words = line.split(' ').map(|word| {
                let is_invite = word.to_lowercase().contains("/invite/");
                if is_invite { ADDRESS } else { word }
            });
            words.collect::<Vec<_>>().join(" ")
        });
        let first = lines.next().unwrap_or_default();
        let text = lines.fold(first, |text, line| text + "\n" + &line);
        self.without_secrets(&text)
    }

    fn without_secrets(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for word in &self.secrets {
            let is_address = word.contains(['.', ':']);
            text = replace(&text, word, if is_address { ADDRESS } else { CODE });
        }
        text
    }

    /// An error of the app, which can have anything in it.
    pub fn clean_error(&self, text: &str) -> String {
        let lines = text.lines().map(|line| {
            let mut line = without_paths(line);
            for title in &self.titles {
                line = replace(&line, title, TITLE);
            }
            let words: Vec<&str> = line.split(' ').collect();
            let mut cleaned: Vec<String> = Vec::new();
            for (at, word) in words.iter().enumerate() {
                let before = at.checked_sub(1).map_or("", |at| words[at]);
                let next = words.get(at + 1).copied().unwrap_or_default();
                cleaned.push(clean_word(before, word, next));
            }
            self.clean(&cleaned.join(" "))
        });
        lines.collect::<Vec<_>>().join("\n")
    }
}

/// How much of `text` is `word`, which is in lower case, if it starts with that.
fn starts_with(text: &str, word: &str) -> Option<usize> {
    let mut wanted = word.chars();
    let mut length = 0;
    for c in text.chars() {
        if wanted.as_str().is_empty() {
            break;
        }
        for c in c.to_lowercase() {
            if wanted.next() != Some(c) {
                return None;
            }
        }
        length += c.len_utf8();
    }
    wanted.as_str().is_empty().then_some(length)
}

/// Replace `word` wherever it is. A short one can be part of many other words,
/// so it has to stand alone.
fn replace(text: &str, word: &str, with: &str) -> String {
    let is_short = word.chars().count() < 5;
    let mut result = String::new();
    let mut rest = text;
    let mut before = None::<char>;
    while let Some(c) = rest.chars().next() {
        let found = starts_with(rest, word).filter(|length| {
            let after = rest[*length..].chars().next();
            let is_open = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            !is_short || (is_open(before) && is_open(after))
        });
        let length = found.unwrap_or(c.len_utf8());
        result.push_str(if found.is_some() {
            with
        } else {
            &rest[..length]
        });
        before = rest[..length].chars().next_back();
        rest = &rest[length..];
    }
    result
}

const SEPARATORS: [char; 2] = ['/', '\\'];

/// The same text without the name in `C:\Users\name\` or `/home/name/`.
fn without_home(line: &str) -> String {
    let mut result = String::new();
    let mut rest = line;
    loop {
        // Only ASCII is folded, so that places in both are the same.
        let lower = rest.to_ascii_lowercase();
        let folders = ["users\\", "users/", "home\\", "home/"];
        let found = folders
            .iter()
            .filter_map(|folder| lower.find(folder).map(|at| at + folder.len()))
            .min();
        let Some(at) = found else {
            return result + rest;
        };
        let name = &rest[at..];
        let length = name.find(SEPARATORS).unwrap_or_else(|| {
            let end = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')');
            name.find(end).unwrap_or(name.len())
        });
        result.push_str(&rest[..at]);
        if length > 0 {
            result.push_str(NAME);
        }
        rest = &name[length..];
    }
}

/// Where a path to a file on the computer starts in `line`.
fn path_start(line: &str) -> Option<usize> {
    let mut before = ' ';
    for (at, c) in line.char_indices() {
        let rest = &line[at..];
        let is_new = !before.is_alphanumeric() && !matches!(before, '/' | '.' | '_' | '-' | ':');
        let mut next = rest.chars().skip(1);
        let (second, third) = (next.next(), next.next());
        let is_separator = |c: Option<char>| c.is_some_and(|c| SEPARATORS.contains(&c));
        let starts = match c {
            '\\' => true,
            '/' if is_new => second.is_some_and(|c| !c.is_whitespace()) && !is_own_path(rest),
            '~' if is_new => is_separator(second),
            'f' if is_new => rest.starts_with("file:/"),
            c if is_new && c.is_ascii_alphabetic() => second == Some(':') && is_separator(third),
            _ => false,
        };
        if starts {
            return Some(at);
        }
        let lower = rest.get(..6).unwrap_or(rest).to_ascii_lowercase();
        if is_new && ["users/", "home/"].iter().any(|it| lower.starts_with(it)) {
            return Some(at);
        }
        before = c;
    }
    None
}

/// Whether this is a path of the page, such as `/app.js:10:5` or `/api/plan`.
fn is_own_path(path: &str) -> bool {
    let end = path.find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ','));
    let path = &path[..end.unwrap_or(path.len())];
    own_path(path).is_some()
}

/// A path of the page without anything that could be an ID.
fn own_path(path: &str) -> Option<String> {
    let path = path.split(['?', '#']).next()?;
    let words = |part: &str| {
        (1..=30).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
    };
    if let Some(rest) = path.strip_prefix("/api/") {
        let parts = rest.split('/').map(|part| {
            let part = part.trim_end_matches(['.', ':', ';']);
            if words(part) { part } else { "…" }
        });
        return Some(format!("/api/{}", parts.collect::<Vec<_>>().join("/")));
    }
    let (file, place) = path.strip_prefix('/')?.split_once(".js")?;
    let is_place = |c: char| c.is_ascii_digit() || c == ':' || c == '.';
    (words(file) && place.chars().all(is_place)).then(|| path.to_owned())
}

/// A path ends with the name of a file, but folders can have spaces in their
/// names. So everything up to the last separator belongs to it, and what comes
/// after that unless it is clearly the name of a file.
fn without_paths(line: &str) -> String {
    let Some(start) = path_start(line) else {
        return line.to_owned();
    };
    let quote = line[..start]
        .chars()
        .next_back()
        .filter(|c| matches!(c, '"' | '\'' | '`' | '('));
    let close = quote.map(|quote| if quote == '(' { ')' } else { quote });
    let rest = &line[start..];
    let (path, after) = match close.and_then(|close| rest.find(close)) {
        Some(end) => rest.split_at(end),
        None => {
            let last = rest.rfind(SEPARATORS).map_or(0, |at| at + 1);
            let name = &rest[last..];
            let end = name.find(char::is_whitespace).unwrap_or(name.len());
            let file = name[..end].trim_end_matches(['.', ',', ':', ';', ')', '"', '\'']);
            let is_file = file
                .rsplit_once('.')
                .is_some_and(|(name, kind)| !name.is_empty() && (1..=5).contains(&kind.len()));
            if is_file {
                rest.split_at(last + file.len())
            } else {
                (rest, "")
            }
        }
    };
    debug_assert!(!path.is_empty());
    format!("{}{PATH}{}", &line[..start], without_paths(after))
}

fn is_address(word: &str) -> bool {
    let (host, port) = word.split_once(':').unwrap_or((word, ""));
    let has_port = !port.is_empty() && port.bytes().next().is_some_and(|b| b.is_ascii_digit());
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() == 4 && labels.iter().all(|label| label.parse::<u8>().is_ok()) {
        return true;
    }
    if word.contains("::") || word.matches(':').count() > 3 {
        let hex = |c: char| c.is_ascii_hexdigit() || matches!(c, ':' | '[' | ']' | '%' | '.');
        return word.chars().all(hex);
    }
    let label = |label: &&str| {
        !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    };
    let last = labels[labels.len() - 1].to_lowercase();
    (host.eq_ignore_ascii_case("localhost") && has_port)
        || (labels.len() > 1
            && labels.iter().all(label)
            && !FILES.contains(&&*last)
            && (DOMAINS.contains(&&*last) || (has_port && last.chars().all(char::is_alphabetic))))
}

/// Something that opens a door or stands for somebody: a key, a code, an ID.
fn is_code(word: &str) -> bool {
    let letters = word.bytes().filter(u8::is_ascii_alphabetic).count();
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let upper = word.bytes().filter(u8::is_ascii_uppercase).count();
    word.chars().all(is_handle)
        && word.len() >= 10
        && (letters >= 32 || (letters > 0 && digits > 0) || upper == word.len())
}

fn clean_word(before: &str, word: &str, next: &str) -> String {
    let is_edge = |c: char| "\"'`()<>{}[],;!?".contains(c);
    let core = word.trim_matches(is_edge).trim_end_matches(['.', ':']);
    let Some(start) = word.find(core).filter(|_| !core.is_empty()) else {
        return word.to_owned();
    };
    let (lead, tail) = (&word[..start], &word[start + core.len()..]);
    let plain = before.trim_matches(is_edge).trim_end_matches(':');
    let before = plain.to_ascii_lowercase();
    let digits = core.bytes().filter(u8::is_ascii_digit).count();
    let cleaned = if let Some((_, rest)) = core.split_once("://") {
        let path = rest.find('/').and_then(|at| own_path(&rest[at..]));
        path.unwrap_or_else(|| ADDRESS.into())
    } else if core.starts_with("/api/") {
        own_path(core).unwrap_or_else(|| PATH.into())
    } else if is_address(core)
        || (core.contains('@') && !core.starts_with('@') && !core.contains(".js"))
        || core.to_ascii_lowercase().contains("/invite/")
    {
        ADDRESS.into()
    } else if is_code(core)
        || (matches!(&*before, "code" | "invite" | "key" | "token") && digits > 0)
    {
        CODE.into()
    } else if digits > 0
        && core
            .chars()
            .all(|c| c.is_ascii_digit() || ",.'+-".contains(c))
        && (digits >= 7
            || next
                .to_ascii_lowercase()
                .trim_matches(is_edge)
                .contains("uec"))
    {
        NUMBER.into()
    } else {
        core.to_owned()
    };
    format!("{lead}{cleaned}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(log: &str) -> Words {
        let mut words = Words::default();
        words.read(log);
        words
    }

    #[test]
    fn players_are_found_in_every_form_the_game_writes() {
        let log = r#"<2026-01-02T03:04:05.678Z> [Notice] <Legacy login response> [CIG-net] User Login Success - Handle[Test_Pilot] - Time[1] [Login]
<2026-01-02T03:04:05.678Z> [Notice] <AccountLoginCharacterStatus_Character> Character: createdAt 1 - updatedAt 2 - geid 200000000001 - accountId 7654321 - name Test_Pilot - state STATE_CURRENT [Login]
<2026-01-02T03:04:05.678Z> [Notice] <Expect Incoming Connection> session=abc nickname="NickEquals" playerGEID=200000000002 [Network]
<2026-01-02T03:04:05.678Z> Logged a start of a status effect! nickname: NickColon, status effect: Dehydrated
<2026-01-02T03:04:05.678Z> [Notice] <X> Marker_1[5] - Added to DataBank of Player: BankPilot[200000000003] - ZonePos: x: 1
<2026-01-02T03:04:05.678Z> [Notice] <X> Marker_1[5] - RemovePlayer - Removed-One[200000000004] added to removed player list
<2026-01-02T03:04:05.678Z> [Notice] <EndMission> MissionId[m] Player[EndPilot] PlayerId[200000000005] CompletionType[Complete]
<2026-01-02T03:04:05.678Z> [Notice] <MissionShared> Received share push message: ownerId[200000000006] - missionId[m]
<2026-01-02T03:04:05.678Z> [Notice] <PlayerLeft> Received PlayerLeft push message for: mission_id m - player_id 200000000007 [Missions]
<2026-01-02T03:04:05.678Z> [Notice] <R> Queued Request[9] Type[QueryInventory] for 'QuotedPilot' [200000000008] Source
<2026-01-02T03:04:05.678Z> [Notice] <A> request of type Notify, Player: SpacedPilot [200000000009], Vehicle: X [1]
<2026-01-02T03:04:05.678Z> [Notice] <SHUDEvent_OnNotification> Added notification "New Member Joined
<2026-01-02T03:04:05.678Z> JoinPilot has joined the channel 'Some Ship Mk V : ShipOwner'.: " [9] to queue.
<2026-01-02T03:04:05.678Z> Le'Display Name is now party leader.: " [9] to queue.
<2026-01-02T03:04:05.678Z> [Notice] <X> Player: Unavailable[0], state for 'Game' and Player: nobody here
<2026-01-02T03:04:05.678Z> [Notice] <X> Tried to get schedule for gateway[200000000010] and for ThingPilot [200000000011]"#;
        let words = words(log);
        let mut names: Vec<_> = words.names.iter().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "bankpilot",
                "endpilot",
                "joinpilot",
                "le'display name",
                "nickcolon",
                "nickequals",
                "quotedpilot",
                "removed-one",
                "shipowner",
                "spacedpilot",
                "test_pilot",
                "thingpilot",
            ]
        );
        let mut numbers: Vec<_> = (1..=11).map(|it| format!("2000000000{it:02}")).collect();
        numbers.push("7654321".into());
        assert_eq!(words.numbers, numbers.into_iter().collect());

        assert!(words.names_somebody("Meet TEST_PILOT there"));
        assert!(words.names_somebody("xBankPilotx"));
        assert!(words.names_somebody("id [7654321]"));
        assert!(!words.names_somebody("x: 97654321.5"), "another number");
        assert!(!words.names_somebody("Deliver to Ruin Station"));
        assert!(!words.names_somebody("Pyro Gateway"));
    }

    fn known() -> Words {
        let mut words = words("Player[Test_Pilot] PlayerId[200000000001] Player[Ice]");
        words.add_community(Community {
            names: vec!["Test Org".into()],
            secrets: vec!["org.testing:8443".into(), "K7M2".into()],
            members: vec!["Mira Öz".into(), "Unnamed player".into(), "Bo".into()],
            titles: vec!["Mira's big one".into(), "Haul".into()],
        });
        words.add_system(["jdoe", "user", ""].map(str::to_owned));
        words
    }

    #[test]
    fn text_of_a_plan_loses_everybody_who_is_known() {
        let words = known();
        for (text, cleaned) in [
            ("Test_Pilot's run", "[name]'s run"),
            ("for MIRA ÖZ and test_pilot2", "for [name] and [name]2"),
            // A short name can be a part of many words.
            (
                "Office of Ice, with service",
                "Office of [name], with service",
            ),
            (
                "Test org haul at org.testing:8443",
                "[community] haul at [address]",
            ),
            (
                "200000000001 and 2000000000012",
                "[number] and 2000000000012",
            ),
            ("Unnamed player", "Unnamed player"),
            ("Bo's boxes", "[name]'s boxes"),
            ("Haul to Ruin Station 🚀", "Haul to Ruin Station 🚀"),
        ] {
            assert_eq!(words.clean(text), cleaned);
        }
    }

    #[test]
    fn paths_leave_an_error_whatever_they_look_like() {
        let words = Words::default();
        for (text, cleaned) in [
            (
                r"Could not open the Star Citizen Game.log at C:\Users\Jane Doe\Games\Game.log.",
                "Could not open the Star Citizen Game.log at [path].",
            ),
            (r"No file C:\Users\Jane Doe", "No file [path]"),
            (
                r"No D:/Old Games/Jane here/x.json: denied",
                "No [path]: denied",
            ),
            (r#"At "/home/jane doe/a b" now"#, r#"At "[path]" now"#),
            ("Read ~/games/Game.log, then stop", "Read [path], then stop"),
            (r"Share \\pc\jane doe\files", "Share [path]"),
            (
                "See file:///home/jane/x.log and more",
                "See [path] and more",
            ),
            (r"In Users\jane\x", "In Users[path]"),
            ("In home/jane/x.log twice /home/jane/y.log", "In [path]"),
            // These say where in the app it went wrong.
            ("TypeError at /app.js:10:5", "TypeError at /app.js:10:5"),
            ("f (http://127.0.0.1:4173/app.js:10:5)", "f (/app.js:10:5)"),
            ("http://192.168.0.7:4173/hauls.js:1:2", "/hauls.js:1:2"),
            (
                "POST /api/plan failed and/or stopped",
                "POST /api/plan failed and/or stopped",
            ),
            (
                "GET /api/community/accounts/a1B2c3 failed",
                "GET /api/community/accounts/… failed",
            ),
            ("a / b", "a / b"),
        ] {
            assert_eq!(words.clean_error(text), cleaned, "{text}");
        }
    }

    #[test]
    fn addresses_codes_and_amounts_leave_an_error() {
        let words = known();
        for (text, cleaned) in [
            (
                "Could not reach the community server at other.testing.example. Check it",
                "Could not reach the community server at [address]. Check it",
            ),
            ("https://org.example/invite/ABCDEFGHJKMN", "[address]"),
            ("org.example/invite/ABCDEFGHJKMN", "[address]"),
            (
                "at 10.1.2.3:4173, or [fe80::1]",
                "at [address], or [[address]]",
            ),
            ("mail jane@org.example!", "mail [address]!"),
            ("code ABCDEFGHJKMN isn't right", "code [code] isn't right"),
            ("party code: X7Q2", "party code: [code]"),
            ("Bearer 0123456789abcdefghijABCDEFGHIJ", "Bearer [code]"),
            ("Paid 12,500 aUEC", "Paid [number] aUEC"),
            ("Balance 12345678", "Balance [number]"),
            (
                "jdoe and Test Org and a user",
                "[name] and [community] and a user",
            ),
            ("Mira's big one isn't a Haul", "[title] isn't a Haul"),
            (
                "state.plan.visits is undefined (12 of 128 SCU)",
                "state.plan.visits is undefined (12 of 128 SCU)",
            ),
            (
                "Unexpected token in cargo-scene-view",
                "Unexpected token in cargo-scene-view",
            ),
        ] {
            assert_eq!(words.clean_error(text), cleaned, "{text}");
        }
    }

    #[test]
    fn the_player_s_own_words_only_lose_what_must_stay_here() {
        let words = known();
        assert_eq!(
            words.clean_own(
                "Test_Pilot here 👋\nIt is C:\\Users\\Jane Doe\\Games, see https://org.example/invite/ABCDEFGHJKMN\nor ORG.testing:8443"
            ),
            "Test_Pilot here 👋\nIt is C:\\Users\\[name]\\Games, see [address]\nor [address]"
        );
        assert_eq!(words.clean_own("/home/jane is it"), "/home/[name] is it");
    }

    #[test]
    fn strange_text_does_no_harm() {
        let words = known();
        for text in [
            "",
            " ",
            "\\",
            "/",
            "~",
            "::",
            "é/é\\é",
            "İİİ test_pilot İ",
            "users/",
            "[",
            "''",
        ] {
            words.clean(text);
            words.clean_own(text);
            words.clean_error(text);
            words.names_somebody(text);
        }
        assert_eq!(words.clean("İİ test_pilot İ"), "İİ [name] İ");
    }
}
