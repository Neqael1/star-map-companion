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

/// Words that the game writes about hauling. A player can be called the same, but
/// the game doesn't write about players there, so these alone name nobody. The
/// names of places are known from the map.
const GAME: &str = "
    a above accepted agricium agricultural aluminum ammonia ammunition and aphorite
    argon at audio b beryl bulk carbon cargo chlorine claim cobalt collect complete
    completed component components composite construction contract copper corundum
    covalex deliver delivery diamond direct distilled dolivine drop dropoff dung
    exchange experienced extra failed family finish fluorine food for fresh from fuel
    gateway gold grade hadanite haul hauler haulers hauling helium hephaestanite
    hydrogen ice in interstellar iodine iron job jump junior lagrange laranite large
    ling local locate maintenance master material materials medical medium member metal
    need needed new nitrogen nyx objective of on opportunity orbit organics pickup
    planetary plastic point pollen potassium pressurized processed pyro quantum quartz
    rank recover recycled red region return rookie salvage scale scrap scu senior
    service ship shipment silicon small solar souvenirs spirits stanton station steel
    stellar stims supplies supply system the tin titanium to trainee transport tritium
    tungsten waste wind with";
/// Links that open something for whoever has them: an invite, a new password, or
/// a sign-in that is under way.
const OPENERS: [&str; 7] = [
    "/invite/",
    "/reset/",
    "%2finvite%2f",
    "%2freset%2f",
    "/signed-in?",
    "/v1/sign-in?",
    "/callback?",
];
/// What stands before a number that is the player's money.
const MONEY: [&str; 11] = [
    "auec", "uec", "balance", "reward", "rewards", "paid", "pays", "earned", "earnings", "price",
    "credits",
];
/// What stands before something that is nobody's business.
const KEYS: [&str; 5] = ["token", "password", "secret", "cookie", "authorization"];
/// The same if there is a digit in it: `code=ENOENT` and `key: "Enter"` tell what
/// went wrong.
const CODES: [&str; 3] = ["key", "code", "invite"];

/// Who is known to this computer: players from the game's log, and members of
/// the community. Everything is in lower case.
#[derive(Default)]
pub struct Words {
    names: BTreeSet<String>,
    numbers: BTreeSet<String>,
    /// Only for text that isn't from the game's log.
    others: BTreeSet<String>,
    community: BTreeSet<String>,
    codes: BTreeSet<String>,
    /// Addresses that are nothing else, wherever they are.
    hosts: BTreeSet<String>,
    /// Those that could be a word too, such as "localhost".
    plain_hosts: BTreeSet<String>,
    places: Vec<String>,
    titles: BTreeSet<String>,
}

/// What the app knows of the community the player is signed in to.
#[derive(Default)]
pub struct Community {
    pub names: Vec<String>,
    /// Its address, with a port if that isn't the usual one, and those of every
    /// other server that was tried.
    pub hosts: Vec<String>,
    /// The code of the player's party, and an invite.
    pub codes: Vec<String>,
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
        for host in community.hosts {
            self.add_host(&host.to_lowercase());
        }
        for code in community.codes.into_iter().filter_map(known) {
            // As it is easier to read out.
            if code.len() == 6 && code.is_ascii() {
                let (start, end) = code.split_at(3);
                self.codes
                    .extend([format!("{start}-{end}"), format!("{start} {end}")]);
            }
            self.codes.insert(code);
        }
        // Short names only count where they stand alone.
        let members = community.members.iter();
        let members = members.map(|name| name.trim().to_lowercase());
        self.others
            .extend(members.filter(|name| name.chars().count() >= 2 && name != "unnamed player"));
    }

    fn add_host(&mut self, host: &str) {
        // One such as `[::1]:8443` has more of these than the one for the port.
        let split = host.rsplit_once(':').filter(|(_, it)| !it.contains(']'));
        let (name, port) = split.unwrap_or((host, ""));
        if !port.is_empty() {
            self.hosts.insert(host.to_owned());
        }
        if !name.contains('.') && !name.starts_with('[') {
            self.plain_hosts.insert(name.to_owned());
            return;
        }
        // What it is a part of tells as much.
        let labels = name.split('.').count();
        let is_number = name.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        if labels > 2
            && !is_number
            && !name.starts_with('[')
            && let Some((_, parent)) = name.split_once('.')
        {
            self.hosts.insert(parent.to_owned());
        }
        self.hosts.insert(name.to_owned());
    }

    /// Tell what the places of the game are called.
    pub fn add_places<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        for name in names {
            // Some have another place in brackets, which the game leaves out.
            let name = name.split(" (").next().unwrap_or(name).to_lowercase();
            self.places.push(name.replace('’', "'"));
        }
    }

    /// Take the name of the account on this computer from its home folder and
    /// from what the system calls it.
    pub fn add_system(&mut self, names: impl IntoIterator<Item = String>) {
        let names = names.into_iter().map(|name| name.trim().to_lowercase());
        let telling = |name: &String| name.chars().count() >= 3 && !ANYBODY.contains(&&**name);
        self.others.extend(names.filter(telling));
    }

    /// Text that the game has written about hauling, without players. Also whether
    /// there were any.
    pub fn without_players(&self, text: &str) -> (String, bool) {
        let is_open = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        let (mut result, mut rest, mut before) = (String::new(), text, None::<char>);
        let mut is_changed = false;
        while let Some(c) = rest.chars().next() {
            let names = self.names.iter().filter(|_| is_open(before));
            let ends = names.filter_map(|name| {
                let length = starts_with(rest, name)?;
                let is_whole = is_open(rest[length..].chars().next());
                let at = text.len() - rest.len();
                let is_somebody = || {
                    !GAME.split_whitespace().any(|word| word == name)
                        && !self.is_in_a_place(text, at, at + length)
                };
                (is_whole && is_somebody()).then_some(length)
            });
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let is_start = before.is_none_or(|c| !c.is_ascii_digit());
            let (length, with) = if let Some(length) = ends.max() {
                (length, Some(NAME))
            } else if is_start && self.numbers.contains(&rest[..digits]) {
                (digits, Some(NUMBER))
            } else {
                (c.len_utf8(), None)
            };
            result.push_str(with.unwrap_or(&rest[..length]));
            is_changed |= with.is_some();
            before = rest[..length].chars().next_back();
            rest = &rest[length..];
        }
        (result, is_changed)
    }

    pub fn names_somebody(&self, text: &str) -> bool {
        self.without_players(text).1
    }

    /// Whether this part of `text` is one of the name of a place.
    fn is_in_a_place(&self, text: &str, start: usize, end: usize) -> bool {
        let text = text.to_lowercase().replace('’', "'");
        // Only where that didn't move anything.
        text.is_ascii()
            && self.places.iter().any(|place| {
                let mut found = text.match_indices(&**place);
                found.any(|(at, _)| at <= start && end <= at + place.len())
            })
    }

    /// Text of a plan, without anybody who is known.
    pub fn clean(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for word in &self.names {
            text = replace(&text, word, NAME);
        }
        self.clean_game(&text)
    }

    /// The same for what the game has written, not a player.
    pub fn clean_game(&self, text: &str) -> String {
        let (text, _) = self.without_players(text);
        let mut text = self.without_secrets(&text);
        for word in &self.community {
            text = replace(&text, word, COMMUNITY);
        }
        for word in &self.others {
            text = replace(&text, word, NAME);
        }
        text
    }

    /// What the player writes is theirs, so only what must never leave the
    /// computer is taken out: the community's address, codes, links that open
    /// something, and the name of the account on this computer in a path.
    pub fn clean_own(&self, text: &str) -> String {
        let lines = text.split_inclusive('\n').map(|line| {
            let line = without_home(line);
            let words = line.split_inclusive(char::is_whitespace).map(|word| {
                let core = word.trim_end();
                let space = &word[core.len()..];
                let (lead, code, tail) = peeled(core);
                if opens_something(core) {
                    format!("{ADDRESS}{space}")
                } else if is_invite(code) || is_secret(code) {
                    format!("{lead}{CODE}{tail}{space}")
                } else {
                    word.to_owned()
                }
            });
            words.collect::<String>()
        });
        self.without_secrets(&lines.collect::<String>())
    }

    fn without_secrets(&self, text: &str) -> String {
        let mut text = text.to_owned();
        // The longest first, or a port would be left behind.
        let mut hosts: Vec<_> = self.hosts.iter().collect();
        hosts.sort_by_key(|host| std::cmp::Reverse(host.len()));
        for host in hosts {
            text = replace(&text, host, ADDRESS);
        }
        // Only where an address belongs, which is also how the app writes them.
        for host in &self.plain_hosts {
            for (start, end) in [
                ("://", ""),
                ("server at ", ""),
                ("one for ", ", or cancel"),
                ("", " tried to send the companion"),
                ("", " doesn't answer like"),
            ] {
                let word = format!("{start}{host}{end}");
                let with = format!("{start}{ADDRESS}{end}");
                text = replace_if(&text, &word, &with, |before, after| {
                    let is_open = |c: Option<char>| c.is_none_or(|c| !is_handle(c));
                    (!start.is_empty() || is_open(before)) && (!end.is_empty() || is_open(after))
                });
            }
        }
        for code in &self.codes {
            text = replace(&text, code, CODE);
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
            let words: Vec<&str> = line.split_inclusive(char::is_whitespace).collect();
            let mut cleaned = String::new();
            for (at, word) in words.iter().enumerate() {
                let before = at.checked_sub(1).map_or("", |at| words[at].trim_end());
                let next = words.get(at + 1).map_or("", |word| word.trim_end());
                let core = word.trim_end();
                cleaned += &clean_pieces(before, core, next);
                cleaned += &word[core.len()..];
            }
            self.clean(&cleaned)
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
    let is_open = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
    replace_if(text, word, with, |before, after| {
        !is_short || (is_open(before) && is_open(after))
    })
}

/// Replace `word` where `fits` says so of what is before and after it.
fn replace_if(
    text: &str,
    word: &str,
    with: &str,
    fits: impl Fn(Option<char>, Option<char>) -> bool,
) -> String {
    let mut result = String::new();
    let mut rest = text;
    let mut before = None::<char>;
    while let Some(c) = rest.chars().next() {
        let found =
            starts_with(rest, word).filter(|length| fits(before, rest[*length..].chars().next()));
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

fn opens_something(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    OPENERS.iter().any(|it| lower.contains(it))
}

/// A code as the server makes them for invites and new passwords.
fn is_invite(word: &str) -> bool {
    let known = |b: u8| b.is_ascii_digit() || b.is_ascii_uppercase() && !b"ILOU".contains(&b);
    word.len() == 12
        && word.bytes().all(known)
        && word.bytes().any(|b| b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_uppercase())
}

/// 32 random bytes, as in keys and in what a sign-in goes by.
fn is_secret(word: &str) -> bool {
    word.len() >= 40
        && word.chars().all(is_handle)
        && word.bytes().any(|b| b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_uppercase())
        && word.bytes().any(|b| b.is_ascii_lowercase())
}

/// A party's code as it is easier to read out: `ABC-234`.
fn is_party(word: &str) -> bool {
    let half = |half: &str| half.len() == 3 && half.bytes().all(|b| b.is_ascii_alphanumeric());
    word.split_once('-')
        .is_some_and(|(start, end)| half(start) && half(end))
        && word.bytes().any(|b| b.is_ascii_digit())
        && word.bytes().any(|b| b.is_ascii_alphabetic())
}

/// A word without what is around it, and that.
fn peeled(word: &str) -> (&str, &str, &str) {
    let is_edge = |c: char| "\"'`()<>{}[],;!?".contains(c);
    let core = word.trim_matches(is_edge).trim_end_matches(['.', ':']);
    let start = word.find(core).unwrap_or_default();
    (&word[..start], core, &word[start + core.len()..])
}

/// The number of an amount such as `4,500` or `4.5M`, and what is written right
/// behind it.
fn amount(word: &str) -> Option<(&str, &str)> {
    let lower = word.to_ascii_lowercase();
    let unit = ["auec", "uec"].iter().find(|unit| lower.ends_with(**unit));
    let (number, unit) = word.split_at(word.len() - unit.map_or(0, |unit| unit.len()));
    let digits = number.trim_end_matches(['k', 'K', 'm', 'M', 'b', 'B']);
    let is_number = number.len() - digits.len() <= 1
        && digits.bytes().any(|b| b.is_ascii_digit())
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || ",.'+-".contains(c));
    is_number.then_some((number, unit))
}

/// Clean a word that may have others in it, such as `host=1.2.3.4`.
fn clean_pieces(before: &str, word: &str, next: &str) -> String {
    const BETWEEN: [char; 7] = ['=', '&', '"', '\'', ';', '{', '}'];
    if word.contains("://") || word.starts_with("/api/") || !word.contains(BETWEEN) {
        return clean_word(before, word, next);
    }
    let mut cleaned = String::new();
    let (mut name, mut between) = (before, String::new());
    let mut rest = word;
    while !rest.is_empty() {
        let end = rest.find(BETWEEN).unwrap_or(rest.len());
        let piece = &rest[..end];
        if piece.chars().any(char::is_alphanumeric) {
            let key = peeled(name).1.to_ascii_lowercase();
            let (lead, core, tail) = peeled(piece);
            let has_digit = core.bytes().any(|b| b.is_ascii_digit());
            let is_given = between.contains(['=', ':'])
                && (KEYS.iter().any(|it| key.contains(it))
                    || has_digit && CODES.iter().any(|it| key.contains(it)));
            // Such as the 500 that a server has answered with.
            let is_status = core.len() < 4 && core.bytes().all(|b| b.is_ascii_digit());
            if is_given && !is_status {
                cleaned += &format!("{lead}{CODE}{tail}");
            } else {
                cleaned += &clean_word(name, piece, if end == rest.len() { next } else { "" });
            }
            name = piece;
            between.clear();
            // As in `"key":"value"`, where this is left over from the piece.
            between.push_str(tail);
        } else {
            cleaned += piece;
            between += piece;
        }
        let Some(c) = rest[end..].chars().next() else {
            break;
        };
        cleaned.push(c);
        between.push(c);
        rest = &rest[end + c.len_utf8()..];
    }
    cleaned
}

fn clean_word(before: &str, word: &str, next: &str) -> String {
    let (lead, core, tail) = peeled(word);
    if core.is_empty() {
        return word.to_owned();
    }
    let before = peeled(before).1.to_ascii_lowercase();
    let next = peeled(next).1.to_ascii_lowercase();
    let digits = core.bytes().filter(u8::is_ascii_digit).count();
    let money = amount(core).filter(|(_, unit)| {
        digits >= 7 || !unit.is_empty() || MONEY.contains(&&*before) || next.ends_with("uec")
    });
    let is_named = matches!(&*before, "code" | "invite" | "key" | "token" | "party");
    let cleaned = if let Some((_, rest)) = core.split_once("://") {
        let path = rest.find('/').and_then(|at| own_path(&rest[at..]));
        path.unwrap_or_else(|| ADDRESS.into())
    } else if core.starts_with("/api/") {
        own_path(core).unwrap_or_else(|| PATH.into())
    } else if opens_something(core)
        || is_address(core)
        || (core.contains('@') && !core.starts_with('@') && !core.contains(".js"))
    {
        ADDRESS.into()
    } else if let Some((_, unit)) = money {
        format!("{NUMBER}{unit}")
    } else if is_code(core) || is_party(core) || (is_named && digits > 0) || before == "bearer" {
        CODE.into()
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
        assert!(words.names_somebody("x_BankPilot_x"));
        assert!(!words.names_somebody("xBankPilotx"), "another name");
        assert!(words.names_somebody("id [7654321]"));
        assert!(!words.names_somebody("x: 97654321.5"), "another number");
        assert!(!words.names_somebody("Deliver to Ruin Station"));
        assert!(!words.names_somebody("Pyro Gateway"));
    }

    fn known() -> Words {
        let mut words = words("Player[Test_Pilot] PlayerId[200000000001] Player[Ice]");
        words.add_community(Community {
            names: vec!["Test Org".into()],
            hosts: vec!["org.testing:8443".into()],
            codes: vec!["K7M2".into()],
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
    fn links_and_codes_leave_what_the_player_writes() {
        let words = known();
        let code = "0123456789AB";
        let secret = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        for (text, cleaned) in [
            (
                format!("See https://any.host/reset/{code} now"),
                "See [address] now",
            ),
            (
                format!("See any.host/Reset/{code}, now"),
                "See [address] now",
            ),
            (
                format!("(https://any.host:8443/invite/{code})"),
                "[address]",
            ),
            (
                format!("http://127.0.0.1:4173/signed-in?code={secret}&state={secret}"),
                "[address]",
            ),
            (
                format!("https://any.host/v1/sign-in?port=4173&state={secret}&challenge=x"),
                "[address]",
            ),
            (
                "https://any.host/v1/discord/callback?code=abc&state=d".into(),
                "[address]",
            ),
            (
                format!("the code {code} and\t{secret}."),
                "the code [code] and\t[code].",
            ),
            ("party k7m2 it was".into(), "party [code] it was"),
        ] {
            assert_eq!(words.clean_own(&text), cleaned, "{text}");
            let error = words.clean_error(&text);
            assert!(!error.contains(code) && !error.contains(secret), "{error}");
        }
        for text in [
            "I reset the plan and/or restarted",
            "Contract 11111111-2222-4333-8444-555555555555 at HUR-L2",
            "ABSOLUTELYNOTHING HAPPENS 200000000001 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert_eq!(words.clean_own(text), text);
        }
    }

    #[test]
    fn a_host_that_is_a_plain_word_is_only_one_where_a_host_belongs() {
        let mut words = Words::default();
        words.add_community(Community {
            hosts: vec![
                "haul:8443".into(),
                "localhost:5150".into(),
                "a.io".into(),
                "[fd00::7]:8443".into(),
            ],
            ..Community::default()
        });
        for (text, cleaned) in [
            ("Haul to Everus, a haul/run", "Haul to Everus, a haul/run"),
            ("https://haul:8443/x", "https://[address]/x"),
            (
                "it is haul:8443 or https://Haul",
                "it is [address] or https://[address]",
            ),
            (
                "The community server at haul has a problem",
                "The community server at [address] has a problem",
            ),
            ("localhost:5150 on localhost", "[address] on localhost"),
            (
                "http://[FD00::7]:8443/x or [fd00::7]",
                "http://[address]/x or [address]",
            ),
            ("The server at [address]", "The server at [address]"),
            ("a.io but not mia.ion", "[address] but not mia.ion"),
        ] {
            assert_eq!(words.clean_own(text), cleaned);
        }
    }

    #[test]
    fn more_forms_of_secrets_and_amounts_leave_an_error() {
        let words = known();
        for (text, cleaned) in [
            ("remoteAddr=1.2.3.4:5 failed", "remoteAddr=[address] failed"),
            ("host=stars.wolves.gaming:8443", "host=[address]"),
            ("token=abc, key=\"x1 y", "token=[code], key=\"[code] y"),
            ("{\"password\":\"hunter\"}", "{\"password\":\"[code]\"}"),
            ("aUEC 4500 left", "aUEC [number] left"),
            (
                "got 4500aUEC and 4.5M aUEC",
                "got [number]aUEC and [number] aUEC",
            ),
            ("4,500.50 aUEC, 12k uec", "[number] aUEC, [number] uec"),
            ("balance 123456 now", "balance [number] now"),
            (
                "balance: 123456, reward=99",
                "balance: [number], reward=[number]",
            ),
            ("no party ABC-234 or abc-234", "no party [code] or [code]"),
            ("no party K7M-2QX here", "no party [code] here"),
            (
                "Authorization: Bearer abc failed",
                "Authorization: Bearer [code] failed",
            ),
            // What helps to find a mistake stays.
            ("code=ENOENT key: \"Enter\"", "code=ENOENT key: \"Enter\""),
            ("x=12 y=3.5 at step=4", "x=12 y=3.5 at step=4"),
            (
                "Deliver 12 of 128 SCU to HUR-L2",
                "Deliver 12 of 128 SCU to HUR-L2",
            ),
            ("HTTP 500 for a[0]=b", "HTTP 500 for a[0]=b"),
        ] {
            assert_eq!(words.clean_error(text), cleaned, "{text}");
        }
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
