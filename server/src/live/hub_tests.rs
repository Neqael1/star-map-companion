use std::pin::pin;

use serde_json::json;

use super::*;

const SECOND: Duration = Duration::from_secs(1);

fn app(number: u8) -> Who {
    device(number, number)
}

/// An app of account `account`, signed in with session `session`.
fn device(account: u8, session: u8) -> Who {
    Who {
        account: format!("a{account}").into(),
        session: [session; 32],
        web: false,
        visible: true,
    }
}

fn hidden(number: u8) -> Who {
    Who {
        visible: false,
        ..app(number)
    }
}

fn browser(account: u8, session: u8) -> Who {
    Who {
        web: true,
        ..device(account, session)
    }
}

/// A hub, and what time it is there.
struct Clock {
    hub: Hub,
    now: Instant,
}

impl Clock {
    fn new() -> Self {
        Self {
            hub: Hub::default(),
            now: Instant::now(),
        }
    }

    /// Do something the way `Live` does.
    fn change<T>(&mut self, work: impl FnOnce(&mut Hub, Instant) -> T) -> T {
        self.hub.settle(self.now);
        let result = work(&mut self.hub, self.now);
        self.hub.settle(self.now);
        result
    }

    fn open(&mut self, who: &Who) -> Opened {
        self.change(|hub, now| hub.open(who, now)).unwrap()
    }

    fn close(&mut self, who: &Who, stream: &Opened) {
        self.change(|hub, now| hub.close(&who.account, stream.number, now));
    }

    fn end(&mut self, sessions: &[u8]) {
        let sessions: Vec<_> = sessions.iter().map(|session| [*session; 32]).collect();
        self.change(|hub, now| hub.end(&sessions, None, now));
    }

    fn new_password(&mut self, account: &str, sessions: &[u8]) {
        let sessions: Vec<_> = sessions.iter().map(|session| [*session; 32]).collect();
        self.change(|hub, now| hub.end(&sessions, Some(account), now));
    }

    /// Time passes, and every app says all the while that it is there.
    fn wait(&mut self, time: Duration) {
        self.now += time;
        let devices = self.hub.members.values_mut().flat_map(|it| &mut it.devices);
        for stream in devices.flat_map(|device| &mut device.streams) {
            stream.heard = stream.heard.map(|_| self.now);
        }
        self.change(|_, _| ());
    }

    fn wait_silently(&mut self, time: Duration) {
        self.now += time;
        self.change(|_, _| ());
    }

    fn make(&mut self, who: &Who) -> String {
        self.change(|hub, now| hub.make(who, name(who), now))
            .unwrap();
        self.party(who).code
    }

    fn join(&mut self, who: &Who, code: &str) -> Result<(), Problem> {
        self.change(|hub, now| hub.join(who, name(who), code, now))
    }

    fn party(&self, who: &Who) -> ShownParty {
        self.hub.party(&who.account).unwrap()
    }

    /// Those that `who` sees online, by number.
    fn online(&self, who: &Who) -> String {
        let state = self.hub.view(&who.account).unwrap();
        state.online.iter().map(|id| &id[1..]).collect()
    }

    /// The members of the party of `who`: the leader marked, those offline in
    /// brackets.
    fn crew(&self, who: &Who) -> String {
        let party = self.party(who);
        let members = party.members.iter().map(|member| {
            let leads = if member.id == party.leader { "*" } else { "" };
            let id = &member.id[1..];
            if member.online {
                format!("{id}{leads}")
            } else {
                format!("({id}{leads})")
            }
        });
        members.collect::<Vec<_>>().join(" ")
    }
}

fn name(who: &Who) -> String {
    format!("Player {}", &who.account[1..])
}

fn is_over(stream: &mut Opened) -> bool {
    stream.ended.try_recv() == Err(oneshot::error::TryRecvError::Closed)
}

#[test]
fn a_new_connection_within_half_a_minute_does_not_show() {
    let mut clock = Clock::new();
    let _watcher = clock.open(&app(1));
    let first = clock.open(&app(2));
    assert_eq!(clock.online(&app(1)), "12");
    clock.close(&app(2), &first);
    assert_eq!(clock.hub.next(), Some(clock.now + GRACE));
    clock.wait(GRACE - SECOND);
    assert_eq!(clock.online(&app(1)), "12");
    let second = clock.open(&app(2));
    assert_eq!(clock.hub.next(), Some(clock.now + SILENCE));
    clock.wait(GRACE * 10);
    assert_eq!(clock.online(&app(1)), "12");
    // The end of the first one, noticed late, changes nothing.
    clock.close(&app(2), &first);
    clock.wait(GRACE);
    assert_eq!(clock.online(&app(1)), "12");
    clock.close(&app(2), &second);
    clock.wait(GRACE);
    assert_eq!(clock.online(&app(1)), "1");
    assert_eq!(clock.hub.members.len(), 1, "nothing is kept of who is gone");
}

#[test]
fn two_computers_are_one_member() {
    let mut clock = Clock::new();
    let _watcher = clock.open(&app(1));
    let here = clock.open(&device(2, 20));
    let there = clock.open(&device(2, 21));
    assert_eq!(clock.online(&app(1)), "12");
    clock.close(&app(2), &here);
    clock.wait(GRACE * 2);
    assert_eq!(clock.online(&app(1)), "12");
    clock.close(&app(2), &there);
    clock.wait(GRACE);
    assert_eq!(clock.online(&app(1)), "1");
}

#[test]
fn the_oldest_of_too_many_streams_is_closed() {
    let mut clock = Clock::new();
    let mut apps: Vec<_> = (0..6).map(|it| clock.open(&device(1, it))).collect();
    let over: Vec<_> = apps.iter_mut().map(is_over).collect();
    assert_eq!(over, [true, true, false, false, false, false]);
    // Browsers take no place from the app, nor the other way round.
    let mut tabs: Vec<_> = (0..5).map(|_| clock.open(&browser(1, 9))).collect();
    let over: Vec<_> = tabs.iter_mut().map(is_over).collect();
    assert_eq!(over, [true, false, false, false, false]);
    assert!(!is_over(&mut apps[2]));
    // Those that lost their place are forgotten with the member.
    for stream in apps.iter().chain(&tabs) {
        clock.close(&app(1), stream);
    }
    clock.wait(GRACE);
    assert!(clock.hub.members.is_empty());
}

#[test]
fn a_browser_watches_without_being_online() {
    let mut clock = Clock::new();
    let tab = clock.open(&browser(1, 1));
    let _other = clock.open(&app(2));
    assert_eq!(clock.online(&app(1)), "2");
    assert_eq!(clock.online(&app(2)), "2");
    clock.close(&app(1), &tab);
    assert!(clock.hub.view("a1").is_none());
}

#[test]
fn who_appears_offline_is_only_seen_by_themselves_and_their_party() {
    let mut clock = Clock::new();
    let _streams = [app(1), hidden(2), app(3)].map(|who| clock.open(&who));
    assert_eq!(clock.online(&app(1)), "13");
    assert_eq!(clock.online(&app(2)), "123");
    let before = clock.hub.view("a1");

    // Nothing they do changes what the others are told.
    let code = clock.make(&hidden(2));
    clock.join(&app(3), &code).unwrap();
    let extra = clock.open(&hidden(2));
    clock.close(&app(2), &extra);
    assert_eq!(clock.hub.view("a1"), before);
    assert_eq!(clock.crew(&app(3)), "2* 3");
    assert_eq!(clock.online(&app(3)), "13", "the list is the same for all");
    clock.end(&[2]);
    assert_eq!(clock.hub.view("a1"), before);
    assert_eq!(clock.crew(&app(3)), "3*");

    clock.change(|hub, _| hub.set_visible("a3", false));
    assert_eq!(clock.online(&app(1)), "1");
    assert!(!clock.hub.view("a3").unwrap().visible);
    clock.change(|hub, _| hub.set_visible("a3", true));
    assert_eq!(clock.online(&app(1)), "13");
}

#[test]
fn strangers_learn_nothing_about_a_party() {
    let mut clock = Clock::new();
    let _streams = [app(1), hidden(2), app(3)].map(|who| clock.open(&who));
    clock.make(&hidden(2));
    clock.make(&app(1));
    // Whether an account is hidden, online or invented, the answer is the same.
    for id in ["a2", "a3", "a9"] {
        let removed = clock.change(|hub, now| hub.remove("a1", id, now));
        assert_eq!(removed, Err(Problem::NotFound));
        assert_eq!(
            clock.change(|hub, _| hub.lead("a1", id)),
            Err(Problem::NotFound)
        );
    }
    assert_eq!(clock.crew(&app(1)), "1*");
}

#[test]
fn a_session_that_ends_takes_the_member_out_at_once() {
    let mut clock = Clock::new();
    let _watcher = clock.open(&app(1));
    let code = clock.make(&app(1));
    let mut here = clock.open(&device(2, 20));
    let mut there = clock.open(&device(2, 21));
    clock.join(&device(2, 20), &code).unwrap();

    // They are still there with the other computer.
    clock.end(&[20]);
    assert!(is_over(&mut here) && !is_over(&mut there));
    assert_eq!(
        (&*clock.online(&app(1)), &*clock.crew(&app(1))),
        ("12", "1* 2")
    );
    clock.end(&[21, 77]);
    assert!(is_over(&mut there));
    assert_eq!(
        (&*clock.online(&app(1)), &*clock.crew(&app(1))),
        ("1", "1*")
    );
}

#[test]
fn signing_out_after_the_stream_has_closed_leaves_no_trace_either() {
    let mut clock = Clock::new();
    let _watcher = clock.open(&app(1));
    let code = clock.make(&app(1));
    // The app closes its stream first and then says that it signs out.
    for later in [Duration::ZERO, GRACE * 2] {
        let stream = clock.open(&app(2));
        clock.join(&app(2), &code).unwrap();
        clock.close(&app(2), &stream);
        clock.wait(later);
        clock.end(&[2]);
        assert_eq!(
            (&*clock.online(&app(1)), &*clock.crew(&app(1))),
            ("1", "1*")
        );
    }
    // An old session that ends is no reason to go.
    let old = clock.open(&device(2, 20));
    clock.close(&app(2), &old);
    clock.wait(GRACE);
    let now = clock.open(&device(2, 21));
    clock.join(&device(2, 21), &code).unwrap();
    clock.end(&[20]);
    clock.close(&app(2), &now);
    assert_eq!(
        (&*clock.online(&app(1)), &*clock.crew(&app(1))),
        ("12", "1* 2")
    );
}

#[test]
fn a_party_waits_a_quarter_of_an_hour_for_who_is_offline() {
    let mut clock = Clock::new();
    let _watcher = clock.open(&app(1));
    let code = clock.make(&app(1));
    let stream = clock.open(&app(2));
    clock.join(&app(2), &code).unwrap();
    clock.close(&app(2), &stream);
    assert_eq!(clock.crew(&app(1)), "1* 2");
    clock.wait(GRACE);
    assert_eq!(clock.crew(&app(1)), "1* (2)");
    assert_eq!(clock.hub.next_to_leave(), Some(clock.now + PARTY_PATIENCE));
    clock.wait(PARTY_PATIENCE - SECOND);
    assert_eq!(clock.crew(&app(1)), "1* (2)");
    let stream = clock.open(&app(2));
    assert_eq!(clock.crew(&app(1)), "1* 2");
    clock.close(&app(2), &stream);
    clock.wait(GRACE);
    clock.wait(PARTY_PATIENCE);
    assert_eq!(clock.crew(&app(1)), "1*");
    assert_eq!(clock.hub.members.len(), 1);

    // Somebody who never had a stream has no more time than that.
    clock.join(&app(3), &code).unwrap();
    assert_eq!(clock.crew(&app(1)), "1* (3)");
    clock.wait(PARTY_PATIENCE);
    assert_eq!(clock.crew(&app(1)), "1*");
}

#[test]
fn the_member_who_has_been_there_longest_and_is_online_leads_next() {
    let mut clock = Clock::new();
    let streams = [1, 2, 3, 4].map(|number| clock.open(&app(number)));
    let code = clock.make(&app(1));
    for number in [2, 3, 4] {
        clock.join(&app(number), &code).unwrap();
    }
    clock.close(&app(2), &streams[1]);
    clock.wait(GRACE);
    assert_eq!(clock.crew(&app(3)), "1* (2) 3 4");
    clock.change(|hub, now| hub.leave("a1", now));
    assert_eq!(clock.crew(&app(3)), "(2) 3* 4");
    assert_eq!(clock.party(&app(3)).code, code);
    clock.change(|hub, _| hub.lead("a3", "a4")).unwrap();
    assert_eq!(clock.crew(&app(3)), "(2) 3 4*");
    // Also when the leader is only gone because of the time.
    clock.close(&app(4), &streams[3]);
    clock.wait(GRACE);
    assert_eq!(clock.crew(&app(3)), "(2) 3 (4*)");
    clock.wait(PARTY_PATIENCE);
    assert_eq!(clock.crew(&app(3)), "3*");
    clock.close(&app(3), &streams[2]);
    clock.wait(GRACE + PARTY_PATIENCE);
    clock.wait(PARTY_PATIENCE);
    assert!(clock.hub.parties.is_empty());
    assert_eq!(
        clock.join(&app(1), &code).map_err(|it| it.describe().1),
        Err("bad_request")
    );
}

#[test]
fn somebody_is_in_one_party_at_a_time() {
    let mut clock = Clock::new();
    let _streams = [1, 2].map(|number| clock.open(&app(number)));
    let first = clock.make(&app(1));
    let second = clock.make(&app(2));
    assert_ne!(first, second);
    assert_eq!(first.len(), CODE_LENGTH);
    assert!(clock.join(&app(1), "000000").is_err());
    assert_eq!(
        clock.party(&app(1)).code,
        first,
        "a wrong code costs nothing"
    );
    // As it may be typed or read out.
    let typed = format!(" {}-{} ", &second[..3], second[3..].to_lowercase());
    clock.join(&app(1), &typed).unwrap();
    assert_eq!(clock.crew(&app(2)), "2* 1");
    assert_eq!(clock.hub.parties.len(), 1, "the empty one is gone");
    clock.join(&app(2), &second).unwrap();
    assert_eq!(clock.crew(&app(2)), "2* 1", "coming again changes nothing");
}

#[test]
fn only_the_leader_decides_and_who_was_removed_needs_the_new_code() {
    let mut clock = Clock::new();
    let _streams = [1, 2, 3].map(|number| clock.open(&app(number)));
    let code = clock.make(&app(1));
    clock.join(&app(2), &code).unwrap();
    for (by, expected) in [("a2", "not_allowed"), ("a3", "bad_request")] {
        let removed = clock.change(|hub, now| hub.remove(by, "a1", now));
        assert_eq!(removed.unwrap_err().describe().1, expected);
        let made = clock.change(|hub, _| hub.lead(by, by));
        assert_eq!(made.unwrap_err().describe().1, expected);
    }
    assert!(
        clock
            .change(|hub, now| hub.remove("a1", "a1", now))
            .is_err()
    );
    clock
        .change(|hub, now| hub.remove("a1", "a2", now))
        .unwrap();
    assert_eq!(clock.crew(&app(1)), "1*");
    assert!(clock.hub.view("a2").unwrap().party.is_none());
    assert!(clock.join(&app(2), &code).is_err());
    let code = clock.party(&app(1)).code;
    clock.join(&app(2), &code).unwrap();
}

#[test]
fn guessing_codes_is_hopeless() {
    let mut clock = Clock::new();
    let _stream = clock.open(&app(1));
    let code = clock.make(&app(1));
    let mut tried = 0;
    let started = clock.now;
    while clock.now < started + Duration::from_secs(60 * 60) {
        if clock.join(&app(2), "nonsense").unwrap_err().describe().1 == "bad_request" {
            tried += 1;
        } else {
            clock.wait(SECOND);
        }
    }
    assert!((60..=71).contains(&tried), "{tried}");
    // The right one isn't told from the others then, and others aren't held up.
    while clock.join(&app(2), "000000") != Err(Problem::RateLimited(60)) {}
    assert_eq!(clock.join(&app(2), &code), Err(Problem::RateLimited(60)));
    clock.join(&app(3), &code).unwrap();
    clock.wait(60 * SECOND);
    clock.join(&app(2), &code).unwrap();
    clock.wait(11 * 60 * SECOND);
    assert!(clock.hub.guesses.left.is_empty());
}

#[test]
fn a_full_party_stays_as_it_is() {
    let mut clock = Clock::new();
    let code = clock.make(&app(0));
    for number in 1..PARTY_SIZE as u8 {
        clock.join(&app(number), &code).unwrap();
    }
    let own = clock.make(&app(100));
    let refused = clock.join(&app(100), &code).unwrap_err();
    assert_eq!(refused.describe().1, "not_allowed");
    assert_eq!(clock.party(&app(100)).code, own);
    clock.change(|hub, now| hub.leave("a7", now));
    clock.join(&app(100), &code).unwrap();
}

#[test]
fn nothing_opens_once_everything_is_closed() {
    let mut clock = Clock::new();
    let mut stream = clock.open(&app(1));
    let code = clock.make(&app(1));
    clock.change(|hub, _| hub.close_all());
    assert!(is_over(&mut stream));
    let refused = clock.change(|hub, now| hub.open(&app(1), now)).err();
    assert_eq!(refused, Some(Problem::Unavailable));
    let refused = clock.change(|hub, now| hub.make(&app(1), "x".into(), now));
    assert_eq!(refused, Err(Problem::Unavailable));
    assert!(clock.join(&app(1), &code).is_err());
    assert!(clock.hub.members.is_empty() && clock.hub.next().is_none());
}

#[test]
fn an_app_that_says_nothing_goes_offline() {
    let mut clock = Clock::new();
    let (ada, bo, tab) = (app(1), app(2), browser(3, 3));
    let _tab = clock.open(&tab);
    let mut silent = clock.open(&ada);
    let mut talks = clock.open(&bo);
    for _ in 0..2 {
        clock.wait_silently(Duration::from_secs(60));
        assert!(clock.hub.here(&bo.session, clock.now));
    }
    clock.wait_silently(Duration::from_secs(29));
    assert!(!is_over(&mut silent));
    assert_eq!(clock.hub.next(), Some(clock.now + SECOND));
    clock.wait_silently(SECOND);
    assert!(is_over(&mut silent));
    assert!(!is_over(&mut talks));
    // As after any other stream, and then it has nothing left to keep.
    assert_eq!(clock.online(&bo), "12");
    assert!(!clock.hub.here(&ada.session, clock.now));
    clock.wait_silently(GRACE);
    assert_eq!(clock.online(&bo), "2");
    // Nobody waits for a word from a browser.
    clock.wait(SILENCE * 10);
    assert_eq!(clock.online(&tab), "2");
}

#[test]
fn a_connection_that_was_given_up_is_not_kept_by_the_next() {
    let mut clock = Clock::new();
    let ada = app(1);
    let mut old = clock.open(&ada);
    clock.wait_silently(Duration::from_secs(100));
    let mut new = clock.open(&ada);
    assert!(clock.hub.here(&ada.session, clock.now));
    clock.wait_silently(Duration::from_secs(50));
    assert!(is_over(&mut old));
    assert!(!is_over(&mut new));
    assert_eq!(clock.online(&ada), "1");
    // Neither a browser nor somebody unknown keeps anything.
    let tab = browser(1, 9);
    let _tab = clock.open(&tab);
    for session in [[9; 32], [77; 32]] {
        assert!(!clock.hub.here(&session, clock.now));
    }
}

#[test]
fn a_new_password_closes_the_streams_but_keeps_the_place_in_the_party() {
    let mut clock = Clock::new();
    let (ada, bo, again) = (app(1), app(2), device(2, 12));
    let _ada = clock.open(&ada);
    let mut stream = clock.open(&bo);
    let mut old_tab = clock.open(&browser(2, 3));
    let mut own_tab = clock.open(&browser(2, 4));
    let code = clock.make(&ada);
    clock.join(&bo, &code).unwrap();

    clock.new_password("a2", &[2, 3]);
    assert!(is_over(&mut stream) && is_over(&mut old_tab));
    assert!(!is_over(&mut own_tab));
    assert_eq!(clock.crew(&ada), "1* 2");
    // The old session is over for good, whatever else ends.
    assert!(!clock.hub.sessions().contains(&bo.session));
    assert!(!clock.hub.here(&bo.session, clock.now));
    clock.end(&[77]);
    clock.wait(GRACE - SECOND);
    assert_eq!(clock.online(&ada), "12");
    clock.wait(SECOND);
    assert_eq!(clock.online(&ada), "1");
    assert_eq!(clock.crew(&ada), "1* (2)");

    // Signed in again, with nothing left of before that would keep them.
    let _back = clock.open(&again);
    assert_eq!(clock.crew(&ada), "1* 2");
    clock.end(&[12]);
    assert_eq!(
        (clock.crew(&ada), clock.online(&ada)),
        ("1*".into(), "1".into())
    );
}

#[test]
fn whoever_does_not_come_back_after_a_new_password_leaves_the_party() {
    let mut clock = Clock::new();
    let (ada, bo) = (app(1), app(2));
    let _ada = clock.open(&ada);
    let _bo = clock.open(&bo);
    let code = clock.make(&bo);
    clock.join(&ada, &code).unwrap();
    clock.new_password("a2", &[2]);
    clock.wait(GRACE);
    assert_eq!(clock.crew(&ada), "(2*) 1");
    clock.wait(PARTY_PATIENCE);
    assert_eq!(clock.crew(&ada), "1*");

    // Signing out within the grace is leaving, not waiting.
    let _bo = clock.open(&bo);
    clock.join(&bo, &clock.party(&ada).code.clone()).unwrap();
    clock.new_password("a2", &[2]);
    let again = device(2, 12);
    let _again = clock.open(&again);
    clock.end(&[12]);
    assert_eq!(
        (clock.crew(&ada), clock.online(&ada)),
        ("1*".into(), "1".into())
    );
}

#[test]
fn an_account_that_is_gone_leaves_at_once_even_after_a_new_password() {
    let mut clock = Clock::new();
    let (ada, bo) = (app(1), app(2));
    let _ada = clock.open(&ada);
    let _bo = clock.open(&bo);
    let mut tab = clock.open(&browser(2, 3));
    let code = clock.make(&bo);
    clock.join(&ada, &code).unwrap();
    clock.new_password("a2", &[2]);
    // It has no session any more whose end could tell.
    assert_eq!(clock.hub.accounts(), ["a1", "a2"]);
    clock.change(|hub, now| hub.forget(&["a2".into(), "a9".into()], now));
    assert_eq!(clock.crew(&ada), "1*");
    assert_eq!(clock.online(&ada), "1");
    assert!(is_over(&mut tab));
    assert!(clock.hub.view("a2").is_none());
}

#[test]
fn appearing_online_again_and_again_comes_to_an_end() {
    let mut clock = Clock::new();
    let show = |clock: &mut Clock, id: &str| clock.change(|hub, now| hub.show_again(id, now));
    let mut shown = 0;
    let started = clock.now;
    while clock.now < started + 3600 * SECOND {
        match show(&mut clock, "a1") {
            Ok(()) => shown += 1,
            Err(refused) => {
                assert_eq!(refused.describe().1, "not_allowed");
                clock.wait(SECOND);
            }
        }
    }
    assert!((60..=66).contains(&shown), "{shown}");
    show(&mut clock, "a2").unwrap();
    clock.wait(6 * 60 * SECOND);
    assert!(clock.hub.shows.left.is_empty());
}

/// Being in `place`, in a ship of that name.
fn at(place: &str) -> Status {
    serde_json::from_value(json!({
        "ship": { "name": "Caterpillar", "class": "DRAK_Caterpillar" }, "place": [place],
    }))
    .unwrap()
}

impl Clock {
    /// Share a status the way `Live` does.
    fn share(&mut self, who: &Who, place: &str) -> Result<(), Problem> {
        let (account, session) = (&who.account, &who.session);
        self.hub.share(account, session, at(place), self.now)
    }

    /// Where the members of the party of `who` are, as far as they say.
    fn places(&self, who: &Who) -> String {
        let party = self.party(who);
        let places = party.members.iter().map(|member| {
            let status = serde_json::to_value(&member.status).unwrap();
            status["place"][0].as_str().unwrap_or("-").to_owned()
        });
        places.collect::<Vec<_>>().join(" ")
    }

    fn make_squad(&mut self, by: &Who, name: &str) -> String {
        self.change(|hub, _| hub.make_squad(&by.account, name))
            .unwrap();
        self.party(by).squads.last().unwrap().id.to_string()
    }

    fn put(&mut self, by: &Who, id: &str, squad: Option<&str>) -> Result<(), Problem> {
        self.change(|hub, _| hub.put_in_squad(&by.account, id, squad))
    }

    fn give_lead(&mut self, by: &Who, squad: &str, lead: Option<&str>) -> Result<(), Problem> {
        self.change(|hub, _| hub.change_squad(&by.account, squad, None, Some(lead)))
    }

    /// The squads of the party of `who`: name, then the members with the lead
    /// marked. Those in none come last.
    fn squads(&self, who: &Who) -> String {
        let party = self.party(who);
        let in_squad = |squad: Option<&Squad>| {
            let members = party.members.iter();
            let members = members.filter(|it| it.squad.as_ref() == squad.map(|squad| &squad.id));
            let shown = members.map(|member| {
                let leads = squad.is_some_and(|squad| squad.lead.as_ref() == Some(&member.id));
                format!("{}{}", &member.id[1..], if leads { "*" } else { "" })
            });
            shown.collect::<String>()
        };
        let squads = party.squads.iter();
        let mut shown: Vec<_> = squads
            .map(|squad| format!("{}:{}", squad.name, in_squad(Some(squad))))
            .collect();
        shown.push(in_squad(None));
        shown.join(" ")
    }
}

/// Whether the stream was woken for something in the party since the last time.
fn was_told(stream: &Opened) -> bool {
    pin!(stream.news.notified()).enable()
}

#[test]
fn only_the_party_is_told_what_somebody_shares() {
    let mut clock = Clock::new();
    let [ada, bo, cy, di] = [app(1), app(2), app(3), app(4)];
    let streams = [&ada, &bo, &cy, &di].map(|who| clock.open(who));
    let tab = clock.open(&browser(1, 9));
    let code = clock.make(&ada);
    clock.join(&bo, &code).unwrap();
    clock.make(&di);
    let before = [&cy, &di].map(|who| clock.hub.view(&who.account));

    clock.share(&bo, "Lorville").unwrap();
    assert_eq!(clock.places(&ada), "- Lorville");
    let told = |streams: &[Opened]| streams.iter().map(was_told).collect::<Vec<_>>();
    assert_eq!(told(&streams), [true, true, false, false]);
    assert!(was_told(&tab));
    // The same again is nothing new.
    clock.share(&bo, "Lorville").unwrap();
    assert_eq!(told(&streams), [false; 4]);
    clock.hub.stop_sharing("a2", &bo.session);
    assert_eq!(clock.places(&ada), "- -");
    assert_eq!(told(&streams), [true, true, false, false]);
    clock.hub.stop_sharing("a2", &bo.session);
    assert_eq!(told(&streams), [false; 4]);
    let after = [&cy, &di].map(|who| clock.hub.view(&who.account));
    assert_eq!(after, before);

    // Who comes later sees it at once.
    clock.share(&bo, "Area18").unwrap();
    clock.join(&cy, &code).unwrap();
    assert_eq!(clock.places(&cy), "- Area18 -");
}

#[test]
fn only_a_connected_app_in_a_party_can_share() {
    let mut clock = Clock::new();
    let (ada, bo) = (app(1), app(2));
    let refused = |result: Result<(), Problem>| result.unwrap_err().describe().1;
    assert_eq!(refused(clock.share(&ada, "x")), "bad_request");
    let stream = clock.open(&ada);
    assert_eq!(refused(clock.share(&ada, "x")), "bad_request");
    let code = clock.make(&ada);
    clock.share(&ada, "x").unwrap();
    // Neither one that never had a stream nor one that has just lost it.
    clock.join(&bo, &code).unwrap();
    assert_eq!(refused(clock.share(&bo, "x")), "bad_request");
    clock.close(&ada, &stream);
    assert_eq!(refused(clock.share(&ada, "y")), "bad_request");
    assert_eq!(clock.places(&ada), "x -");
    // Nor a browser, or a session that isn't theirs.
    let _tab = clock.open(&browser(1, 9));
    let _bo = clock.open(&bo);
    for session in [9, 2, 77] {
        assert!(clock.share(&device(1, session), "y").is_err());
    }
    // To stop always works.
    for who in [&bo, &app(3), &device(1, 77)] {
        clock.hub.stop_sharing(&who.account, &who.session);
    }
    assert_eq!(clock.places(&ada), "x -");
}

#[test]
fn a_status_belongs_to_the_device_that_sent_the_last_one() {
    let mut clock = Clock::new();
    let (here, there) = (device(1, 10), device(1, 11));
    let first = clock.open(&here);
    let second = clock.open(&there);
    clock.make(&here);
    clock.share(&here, "Lorville").unwrap();
    // The other computer shares nothing, and neither ends it nor keeps it.
    clock.hub.stop_sharing(&there.account, &there.session);
    assert_eq!(clock.places(&here), "Lorville");
    clock.close(&here, &first);
    assert_eq!(clock.hub.next(), Some(clock.now + GRACE));
    clock.wait(GRACE - SECOND);
    assert_eq!(clock.places(&here), "Lorville");
    clock.wait(SECOND);
    assert_eq!((&*clock.crew(&here), &*clock.places(&here)), ("1*", "-"));

    // A short break changes nothing.
    let first = clock.open(&here);
    clock.share(&here, "Lorville").unwrap();
    clock.close(&here, &first);
    clock.wait(GRACE - SECOND);
    let first = clock.open(&here);
    clock.wait(GRACE * 2);
    assert_eq!(clock.places(&here), "Lorville");

    // The last one counts, and then the first has no part in it any more.
    clock.share(&there, "Area18").unwrap();
    clock.hub.stop_sharing(&here.account, &here.session);
    clock.close(&here, &first);
    clock.wait(GRACE);
    assert_eq!(clock.places(&here), "Area18");
    clock.end(&[10]);
    assert_eq!(clock.places(&here), "Area18");
    let _first = clock.open(&device(1, 12));
    clock.close(&there, &second);
    clock.end(&[11]);
    assert_eq!((&*clock.crew(&here), &*clock.places(&here)), ("1*", "-"));
}

#[test]
fn a_status_never_outlasts_what_it_was_shared_for() {
    type End = fn(&mut Clock, &Opened);
    let bo = app(2);
    // Each time Bo is still in the party afterwards, or comes back.
    let ends: [(&str, End); 7] = [
        ("switched off", |clock, _| {
            clock.hub.stop_sharing("a2", &[2; 32]);
        }),
        ("offline", |clock, stream| {
            clock.close(&app(2), stream);
            clock.wait(GRACE);
        }),
        ("silent", |clock, _| {
            clock.wait_silently(SILENCE);
            clock.wait_silently(GRACE);
        }),
        ("left", |clock, _| {
            clock.change(|hub, now| hub.leave("a2", now));
        }),
        ("removed", |clock, _| {
            clock
                .change(|hub, now| hub.remove("a1", "a2", now))
                .unwrap();
        }),
        ("new password", |clock, _| clock.new_password("a2", &[2])),
        ("another party", |clock, _| {
            clock.make(&app(2));
        }),
    ];
    for (why, end) in ends {
        let mut clock = Clock::new();
        let _ada = clock.open(&app(1));
        let stream = clock.open(&bo);
        let code = clock.make(&app(1));
        clock.join(&bo, &code).unwrap();
        clock.share(&bo, "Lorville").unwrap();
        assert_eq!(clock.places(&bo), "- Lorville", "{why}");
        end(&mut clock, &stream);
        assert!(!clock.places(&app(1)).contains("Lorville"), "{why}");
        if clock.hub.own("a2").is_ok() {
            assert!(!clock.places(&bo).contains("Lorville"), "{why}");
        }
        let _again = clock.open(&device(2, 20));
        let _ = clock.join(&bo, &clock.party(&app(1)).code);
        assert_eq!(clock.places(&app(1)), "- -", "{why}");
    }

    // Without the account or its session there is no member either.
    let gone: [fn(&mut Clock); 2] = [
        |clock| clock.end(&[2]),
        |clock| clock.change(|hub, now| hub.forget(&["a2".into()], now)),
    ];
    for end in gone {
        let mut clock = Clock::new();
        let _streams = [app(1), app(2)].map(|who| clock.open(&who));
        let code = clock.make(&app(1));
        clock.join(&bo, &code).unwrap();
        clock.share(&bo, "Lorville").unwrap();
        end(&mut clock);
        assert_eq!(clock.places(&app(1)), "-");
        clock.join(&bo, &code).unwrap();
        assert_eq!(clock.places(&app(1)), "- -");
    }
}

#[test]
fn sharing_again_and_again_comes_to_an_end_but_not_stopping() {
    let mut clock = Clock::new();
    let _streams = [1, 2].map(|number| clock.open(&app(number)));
    let code = clock.make(&app(1));
    clock.join(&app(2), &code).unwrap();
    for number in 0..10 {
        clock.share(&app(1), &number.to_string()).unwrap();
    }
    assert_eq!(clock.share(&app(1), "x"), Err(Problem::RateLimited(3)));
    assert_eq!(clock.places(&app(1)), "9 -");
    clock.share(&app(2), "y").unwrap();
    clock.hub.stop_sharing("a1", &app(1).session);
    assert_eq!(clock.places(&app(1)), "- y");
    // Leaving and coming back is no way around it.
    clock.join(&app(1), "wrong").unwrap_err();
    clock.change(|hub, now| hub.leave("a1", now));
    clock.join(&app(1), &code).unwrap();
    assert_eq!(clock.share(&app(1), "x"), Err(Problem::RateLimited(3)));
    clock.wait(3 * SECOND);
    clock.share(&app(1), "x").unwrap();
    assert!(clock.share(&app(1), "z").is_err());
    clock.wait(60 * SECOND);
    assert!(clock.hub.statuses.left.is_empty());
}

#[test]
fn a_status_is_cleaned_and_can_only_be_so_long() {
    let checked = |status: serde_json::Value| {
        let status: Status = serde_json::from_value(status).unwrap();
        status.checked().map(|it| serde_json::to_value(it).unwrap())
    };
    let sent = json!({
        "ship": { "name": " Drake\u{202e}  Cutter\n", "class": "", "crew": 2 },
        "place": ["Stanton", "\u{200b}", " ", "Hurston\u{0}"],
        "money": 7,
    });
    let expected = json!({
        "ship": { "name": "Drake Cutter", "class": "" }, "place": ["Stanton", "Hurston"],
    });
    assert_eq!(checked(sent), Ok(expected));
    let nowhere = json!({ "ship": null, "place": [] });
    let nameless = json!({ "ship": { "name": " ", "class": "" }, "place": [""] });
    assert_eq!(checked(nowhere.clone()), Ok(nowhere.clone()));
    assert_eq!(checked(nameless), Ok(nowhere));

    let (fits, long) = ("é".repeat(80), "é".repeat(81));
    let full = json!({ "ship": { "name": fits, "class": fits }, "place": vec![&fits; 8] });
    assert_eq!(checked(full.clone()), Ok(full));
    // Nothing is cut off without a word.
    let split = format!("{fits} x");
    for wrong in [
        json!({ "ship": { "name": long, "class": "" }, "place": [] }),
        json!({ "ship": { "name": "", "class": long }, "place": [] }),
        json!({ "ship": null, "place": [split] }),
        json!({ "ship": null, "place": vec!["x"; 9] }),
    ] {
        assert_eq!(checked(wrong).unwrap_err().describe().1, "bad_request");
    }
}

#[test]
fn the_largest_party_fits_into_a_line_that_the_app_reads() {
    let mut clock = Clock::new();
    let who = |number: usize| Who {
        account: format!("{number:022}").into(),
        session: std::array::from_fn(|at| number.to_le_bytes().get(at).copied().unwrap_or(0)),
        web: false,
        visible: true,
    };
    // Far more than can be connected.
    let _streams: Vec<_> = (0..1000).map(|number| clock.open(&who(number))).collect();
    let widest = |length| "\u{1f680}".repeat(length);
    let code = {
        let name = widest(64);
        clock.change(|hub, now| hub.make(&who(0), name, now))
    };
    code.unwrap();
    let code = clock.party(&who(0)).code;
    let squads: Vec<_> = (0..10)
        .map(|number| clock.make_squad(&who(0), &format!("{number}{}", widest(23))))
        .collect();
    let status = json!({
        "ship": { "name": widest(80), "class": widest(80) }, "place": vec![widest(80); 8],
    });
    let status: Status = serde_json::from_value(status).unwrap();
    for number in 0..PARTY_SIZE {
        let member = who(number);
        clock
            .change(|hub, now| hub.join(&member, widest(64), &code, now))
            .unwrap();
        clock
            .put(&member, &member.account, Some(&squads[number % 10]))
            .unwrap();
        let status = status.clone().checked().unwrap();
        let now = clock.now;
        clock
            .hub
            .share(&member.account, &member.session, status, now)
            .unwrap();
        let slug = "x".repeat(64);
        let card = json!({ "ship": { "id": slug, "name": widest(80) }, "state": slug });
        let card: Card = serde_json::from_value(card).unwrap();
        let shown = card.checked().unwrap();
        let at = 4_000_000_000;
        let shown = clock.hub.show_card(&member.account, shown, at, now);
        shown.unwrap();
        let percent = 100;
        let vitals = json!({
            "vehicle": {
                "name": widest(80), "class": widest(80), "kind": "ground", "health": percent,
                "shields": { "level": percent, "faces": vec![percent; 4] },
                "warnings": [
                    "missile", "hit", "proximity", "power", "weapons", "thrusters", "shields",
                    "cooling", "quantum", "radar",
                ],
                "decoys": 9999, "noise": 9999, "weapons": { "ready": 9999, "total": 9999 },
                "landed": false, "mode": "stealth",
                "quantum": { "state": "traveling", "destination": widest(80), "eta": 86_400 },
            },
            "player": {
                "health": percent, "oxygen": percent, "hunger": percent, "thirst": percent,
                "condition": "downed", "seat": "gunner",
            },
        });
        let vitals = Some(serde_json::from_value(vitals).unwrap());
        let shared = clock.hub.share_vitals(&member.session, vitals, now);
        shared.unwrap();
    }
    // For as many hauls as it can be, and with a part of all there can be, each
    // with a party.
    let id = |number: usize| format!("{number:022}");
    for number in 0..200 {
        let by = who(number);
        if number > 0 && number < PARTY_SIZE {
            continue;
        }
        for haul in if number == 0 {
            0..10
        } else {
            number..number + 1
        } {
            let concerns = [id(0), id(number)].into();
            let entered = clock.change(|hub, now| {
                hub.enter_for_haul(&by, widest(64), &id(haul), concerns, None, now)
            });
            entered.unwrap();
        }
    }
    let state = clock.hub.view(&who(0).account).unwrap();
    assert_eq!(state.party.as_ref().unwrap().members.len(), PARTY_SIZE);
    assert_eq!(state.party.as_ref().unwrap().hauls.len(), 10);
    assert_eq!(state.haul_parties.len(), 160);
    let line = serde_json::to_vec(&state).unwrap().len();
    assert!(line < 256 * 1024, "{line}");
    let (told, known) = (ToldVitals::default(), state.known());
    let news = clock.hub.vitals_for(&who(0).account, &told, &known);
    let line = serde_json::to_vec(&news.unwrap()).unwrap().len();
    assert!((50 * 1024..256 * 1024).contains(&line), "{line}");
}

#[test]
fn the_leader_makes_squads_and_everybody_chooses_their_own() {
    let mut clock = Clock::new();
    let [ada, bo, cy] = [app(1), app(2), app(3)];
    let _streams = [&ada, &bo, &cy].map(|who| clock.open(who));
    let code = clock.make(&ada);
    clock.join(&bo, &code).unwrap();
    let red = clock.make_squad(&ada, " Red  Team ");
    let blue = clock.make_squad(&ada, "Blue");
    assert_eq!(clock.squads(&bo), "Red Team: Blue: 12");
    clock.put(&bo, "a2", Some(&red)).unwrap();
    clock.put(&ada, "a1", Some(&red)).unwrap();
    assert_eq!(clock.squads(&bo), "Red Team:12 Blue: ");
    // Who comes later is told all of it.
    clock.join(&cy, &code).unwrap();
    assert_eq!(clock.squads(&cy), "Red Team:12 Blue: 3");
    clock.put(&ada, "a3", Some(&blue)).unwrap();
    clock.put(&ada, "a2", Some(&blue)).unwrap();
    assert_eq!(clock.squads(&cy), "Red Team:1 Blue:23 ");
    clock.put(&bo, "a2", None).unwrap();

    // All else is up to the leader, and who has no party has nothing to say.
    let di = app(4);
    let _di = clock.open(&di);
    for (by, expected) in [(&bo, "not_allowed"), (&di, "bad_request")] {
        let by = &*by.account;
        let refused = [
            clock.change(|hub, _| hub.make_squad(by, "Green")),
            clock.change(|hub, _| hub.change_squad(by, &red, Some("Green"), None)),
            clock.change(|hub, _| hub.change_squad(by, &red, None, None)),
            clock.change(|hub, _| hub.delete_squad(by, &red)),
            clock.change(|hub, _| hub.put_in_squad(by, "a3", None)),
            clock.change(|hub, _| hub.put_in_squad(by, "a9", None)),
        ];
        for refused in refused {
            assert_eq!(refused.unwrap_err().describe().1, expected);
        }
    }
    // What isn't in this party isn't told apart from what doesn't exist.
    clock.make(&di);
    let other = clock.make_squad(&di, "Other");
    for wrong in [&*other, "x"] {
        let refused = [
            clock.put(&ada, "a1", Some(wrong)),
            clock.change(|hub, _| hub.change_squad("a1", wrong, Some("Green"), None)),
            clock.change(|hub, _| hub.delete_squad("a1", wrong)),
        ];
        assert_eq!(refused, [Err(Problem::NotFound); 3]);
    }
    for stranger in ["a4", "a9"] {
        let refused = clock.put(&ada, stranger, Some(&red));
        assert_eq!(refused, Err(Problem::NotFound));
    }
    assert_eq!(clock.squads(&cy), "Red Team:1 Blue:3 2");
}

#[test]
fn a_squad_is_led_by_somebody_who_is_in_it() {
    let mut clock = Clock::new();
    let [ada, bo, cy] = [app(1), app(2), app(3)];
    let _streams = [&ada, &bo, &cy].map(|who| clock.open(who));
    let code = clock.make(&ada);
    clock.join(&bo, &code).unwrap();
    clock.join(&cy, &code).unwrap();
    let red = clock.make_squad(&ada, "Red");
    let blue = clock.make_squad(&ada, "Blue");
    let mut refused = Vec::new();
    clock.put(&cy, "a3", Some(&blue)).unwrap();
    for id in ["a2", "a3", "a9"] {
        refused.push(clock.give_lead(&ada, &red, Some(id)).unwrap_err());
    }
    assert_eq!(refused[0].describe().1, "bad_request");
    assert!(refused.iter().all(|it| *it == refused[0]));

    let lead_red = |clock: &mut Clock| {
        clock.put(&bo, "a2", Some(&red)).unwrap();
        clock.give_lead(&ada, &red, Some("a2")).unwrap();
        assert_eq!(clock.squads(&ada), "Red:2* Blue:3 1");
    };
    lead_red(&mut clock);
    // Staying is not leaving.
    clock.put(&bo, "a2", Some(&red)).unwrap();
    clock.give_lead(&ada, &red, None).unwrap();
    assert_eq!(clock.squads(&ada), "Red:2 Blue:3 1");
    lead_red(&mut clock);
    clock.put(&bo, "a2", Some(&blue)).unwrap();
    clock.put(&bo, "a2", Some(&red)).unwrap();
    assert_eq!(clock.squads(&ada), "Red:2 Blue:3 1");
    lead_red(&mut clock);
    clock.change(|hub, now| hub.leave("a2", now));
    clock.join(&bo, &code).unwrap();
    assert_eq!(clock.squads(&ada), "Red: Blue:3 12");

    // Without the squad its members are still there, and without its leader the
    // party still has its squads.
    clock.put(&bo, "a2", Some(&red)).unwrap();
    clock.change(|hub, _| hub.delete_squad("a1", &red)).unwrap();
    assert_eq!(clock.squads(&ada), "Blue:3 12");
    clock.give_lead(&ada, &blue, Some("a3")).unwrap();
    clock.end(&[1]);
    assert_eq!(clock.crew(&cy), "3* 2");
    assert_eq!(clock.squads(&cy), "Blue:3* 2");
    clock.make_squad(&cy, "Red");
}

#[test]
fn a_leader_can_sort_a_whole_party_but_nobody_can_go_on_forever() {
    let mut clock = Clock::new();
    let ada = app(0);
    let code = clock.make(&ada);
    for number in 1..PARTY_SIZE as u8 {
        clock.join(&app(number), &code).unwrap();
    }
    let put = |clock: &mut Clock, by: &Who, id: &str, squad: Option<&str>| {
        clock.change(|hub, now| {
            hub.change_squads(&by.account, now, |hub, by| hub.put_in_squad(by, id, squad))
        })
    };
    for number in 0..10 {
        let name = format!("Squad {number}");
        let made = clock
            .change(|hub, now| hub.change_squads("a0", now, |hub, by| hub.make_squad(by, &name)));
        made.unwrap();
    }
    let squads = clock.party(&ada).squads;
    let squads: Vec<_> = squads.iter().map(|squad| &*squad.id).collect();
    for number in 0..PARTY_SIZE {
        put(
            &mut clock,
            &ada,
            &format!("a{number}"),
            Some(squads[number % 10]),
        )
        .unwrap();
    }
    for (number, squad) in squads.iter().enumerate() {
        let lead = format!("a{number}");
        let led = clock.change(|hub, now| {
            hub.change_squads("a0", now, |hub, by| {
                hub.change_squad(by, squad, None, Some(Some(&lead)))
            })
        });
        led.unwrap();
    }

    // What changes nothing, or is refused, doesn't count.
    for _ in 0..200 {
        put(&mut clock, &ada, "a7", Some(squads[7])).unwrap();
        assert_eq!(put(&mut clock, &ada, "a99", None), Err(Problem::NotFound));
    }
    // Who switches on and on is slowed down, and nobody else is.
    let bo = app(1);
    let started = clock.now;
    let mut changes = 0;
    while clock.now < started + 600 * SECOND {
        match put(&mut clock, &bo, "a1", Some(squads[changes % 10])) {
            Ok(()) => changes += 1,
            Err(refused) => {
                assert!(
                    matches!(refused, Problem::TooOften(_, 1..=5)),
                    "{refused:?}"
                );
                clock.wait(SECOND);
            }
        }
    }
    assert!((230..=241).contains(&changes), "{changes}");
    put(&mut clock, &ada, "a2", None).unwrap();
    // Leaving and coming back is no way around it.
    let _ = put(&mut clock, &bo, "a1", None);
    clock.change(|hub, now| hub.leave("a1", now));
    clock.join(&bo, &code).unwrap();
    assert!(put(&mut clock, &bo, "a1", Some(squads[0])).is_err());
    clock.wait(601 * SECOND);
    assert!(clock.hub.squad_changes.left.is_empty());
}

#[test]
fn only_news_of_ships_and_places_can_wait() {
    let mut clock = Clock::new();
    let [ada, bo, cy] = [app(1), app(2), app(3)];
    let _ada = clock.open(&ada);
    let bos = clock.open(&bo);
    let code = clock.make(&ada);
    clock.join(&bo, &code).unwrap();
    let red = clock.make_squad(&ada, "Red");
    let mut told = clock.hub.view("a1").unwrap();
    let mut may_wait = |clock: &Clock| {
        let state = clock.hub.view("a1").unwrap();
        let may_wait = state.may_wait(&told);
        told = state;
        may_wait
    };
    clock.share(&bo, "Lorville").unwrap();
    assert!(may_wait(&clock));
    clock.share(&bo, "Area18").unwrap();
    clock.share(&ada, "Area18").unwrap();
    assert!(may_wait(&clock));
    clock.hub.stop_sharing("a2", &bo.session);
    clock.share(&ada, "Orison").unwrap();
    assert!(!may_wait(&clock), "somebody shares nothing any more");
    clock.share(&ada, "Lorville").unwrap();
    clock.put(&bo, "a2", Some(&red)).unwrap();
    assert!(!may_wait(&clock), "a squad");
    clock.share(&ada, "Area18").unwrap();
    clock.join(&cy, &code).unwrap();
    assert!(!may_wait(&clock), "a new member");
    clock.share(&ada, "Orison").unwrap();
    clock.close(&bo, &bos);
    clock.wait(GRACE);
    assert!(!may_wait(&clock), "offline");
    clock.change(|hub, now| hub.leave("a1", now));
    assert!(!may_wait(&clock), "no party");
}

#[test]
fn squads_have_different_names_and_there_are_only_so_many() {
    let mut clock = Clock::new();
    let ada = app(1);
    let _stream = clock.open(&ada);
    clock.make(&ada);
    let red = clock.make_squad(&ada, "Red");
    let rename = |clock: &mut Clock, name: &str| {
        clock.change(|hub, _| hub.change_squad("a1", &red, Some(name), Some(None)))
    };
    let long = "é".repeat(25);
    let split = format!("{} x", "é".repeat(24));
    for wrong in [
        "",
        " \u{200b}",
        "\u{3164}",
        "RED",
        "r\u{200d}ed ",
        &long,
        &split,
    ] {
        let made = clock.change(|hub, _| hub.make_squad("a1", wrong));
        assert_eq!(made.unwrap_err().describe().1, "bad_request", "{wrong}");
    }
    // Its own name is no other's.
    rename(&mut clock, "RED").unwrap();
    rename(&mut clock, &long[..48]).unwrap();
    for number in 2..=10 {
        clock.make_squad(&ada, &format!("Squad {number}"));
    }
    let made = clock.change(|hub, _| hub.make_squad("a1", "One more"));
    assert_eq!(made.unwrap_err().describe().1, "bad_request");
    // All or nothing.
    let changed =
        clock.change(|hub, _| hub.change_squad("a1", &red, Some("New"), Some(Some("a1"))));
    assert!(changed.is_err() && rename(&mut clock, "squad 7").is_err());
    let party = clock.party(&ada);
    assert_eq!(*party.squads[0].name, long[..48]);
    assert_eq!(*party.squads[9].name, *"Squad 10");
}

impl Clock {
    /// Press the button for the party of a haul that concerns these, by number.
    fn press(&mut self, who: &Who, haul: &str, concerns: &str) -> Result<(), Problem> {
        self.press_for(None, who, haul, concerns)
    }

    /// The same for somebody who agreed to that.
    fn press_for(
        &mut self,
        expected: impl Into<Option<Expected>>,
        who: &Who,
        haul: &str,
        concerns: &str,
    ) -> Result<(), Problem> {
        let (expected, concerns) = (expected.into(), accounts(concerns));
        self.change(|hub, now| hub.enter_for_haul(who, name(who), haul, concerns, expected, now))
    }

    /// Hauls have changed: whom those with a party that are open concern now.
    fn hauls_change(&mut self, open: &[(&str, &str)]) {
        let open = open.iter();
        let open = open.map(|(haul, concerns)| ((*haul).into(), accounts(concerns)));
        self.hub.tell_hauls(self.hub.hauls() + 1, open.collect());
    }

    /// What `who` is told of the parties of hauls.
    fn haul_parties(&self, who: &Who) -> String {
        let shown = self.hub.view(&who.account).unwrap().haul_parties;
        let shown = shown.iter().map(|it| format!("{}:{}", it.haul, it.members));
        shown.collect::<Vec<_>>().join(" ")
    }

    /// The hauls that the party of `who` is for.
    fn is_for(&self, who: &Who) -> String {
        self.party(who).hauls.join(" ")
    }
}

fn accounts(numbers: &str) -> HashSet<String> {
    numbers.chars().map(|number| format!("a{number}")).collect()
}

fn refusal(result: Result<(), Problem>) -> &'static str {
    result.unwrap_err().describe().1
}

#[test]
fn a_haul_has_one_party_which_whom_it_concerns_enter_without_a_code() {
    let mut clock = Clock::new();
    let [ada, bo, cy, di] = [app(1), app(2), app(3), app(4)];
    let _streams = [&ada, &bo, &cy, &di].map(|who| clock.open(who));
    clock.press(&ada, "h1", "123").unwrap();
    assert_eq!(
        (clock.crew(&ada), clock.is_for(&ada)),
        ("1*".into(), "h1".into())
    );
    let code = clock.party(&ada).code;
    // Whoever comes leaves the party they were in, which goes on.
    let other = clock.make(&bo);
    clock.join(&di, &other).unwrap();
    clock.press(&bo, "h1", "123").unwrap();
    assert_eq!((&*clock.crew(&ada), &*clock.crew(&di)), ("1* 2", "4*"));
    assert_eq!(clock.party(&bo).code, code);
    // A code is as good.
    clock.join(&cy, &code).unwrap();
    assert_eq!(clock.is_for(&cy), "h1");

    // Pressed twice, nothing changes, neither for the leader nor for others.
    let before = [&ada, &bo, &di].map(|who| clock.hub.view(&who.account));
    for who in [&ada, &bo] {
        clock.press(who, "h1", "123").unwrap();
    }
    let after = [&ada, &bo, &di].map(|who| clock.hub.view(&who.account));
    assert_eq!(after, before);
    assert_eq!(clock.hub.parties.len(), 2);
}

#[test]
fn a_leader_brings_the_party_along_and_everybody_else_starts_another() {
    let mut clock = Clock::new();
    let [ada, bo, cy] = [app(1), app(2), app(3)];
    let _streams = [&ada, &bo, &cy].map(|who| clock.open(who));
    let code = clock.make(&ada);
    clock.join(&bo, &code).unwrap();
    clock.join(&cy, &code).unwrap();
    clock.press(&ada, "h2", "12").unwrap();
    clock.press(&ada, "h1", "12").unwrap();
    assert_eq!(clock.party(&ada).code, code);
    assert_eq!(clock.crew(&ada), "1* 2 3");
    // In the order it became theirs. What others are told has one of its own.
    assert_eq!(clock.is_for(&cy), "h2 h1");
    assert_eq!(clock.haul_parties(&ada), "h1:3 h2:3");
    // One party for two hauls: Bo is in that of the other as well.
    clock.press(&bo, "h2", "12").unwrap();
    assert_eq!(clock.crew(&ada), "1* 2 3");

    // Bo doesn't lead it, so this is a party of his own.
    clock.press(&bo, "h3", "2").unwrap();
    assert_eq!((&*clock.crew(&ada), &*clock.crew(&bo)), ("1* 3", "2*"));
    assert_eq!((&*clock.is_for(&ada), &*clock.is_for(&bo)), ("h2 h1", "h3"));
    // Whoever leads next can bring it along, and who did before can't.
    clock.change(|hub, _| hub.lead("a1", "a3")).unwrap();
    clock.press(&cy, "h4", "13").unwrap();
    assert_eq!(clock.is_for(&ada), "h2 h1 h4");
    clock.press(&ada, "h5", "1").unwrap();
    assert_eq!((&*clock.crew(&cy), &*clock.is_for(&ada)), ("3*", "h5"));
    assert_eq!(clock.is_for(&cy), "h2 h1 h4");
}

#[test]
fn nobody_leaves_a_party_for_another_than_they_agreed_to() {
    use Expected::{Join, Start};
    let mut clock = Clock::new();
    let [ada, bo, cy] = [app(1), app(2), app(3)];
    let _streams = [&ada, &bo, &cy].map(|who| clock.open(who));
    let changed = Err(Problem::PartyChanged);
    // Ada wants to bring hers along, but Bo has just started one.
    let code = clock.make(&ada);
    clock.join(&cy, &code).unwrap();
    // The one he meant to join before that had just ended.
    assert_eq!(clock.press_for(Join, &bo, "h1", "12"), changed);
    assert!(clock.hub.view("a2").unwrap().party.is_none());
    clock.press_for(Start, &bo, "h1", "12").unwrap();
    let before = [&ada, &bo, &cy].map(|who| clock.hub.view(&who.account));
    // However often: it uses up nothing.
    for _ in 0..20 {
        assert_eq!(clock.press_for(Start, &ada, "h1", "12"), changed);
        assert_eq!(clock.press_for(Join, &ada, "h2", "12"), changed);
    }
    let after = [&ada, &bo, &cy].map(|who| clock.hub.view(&who.account));
    assert_eq!(after, before);
    // Whoever is in it has what they wanted, either way.
    for expected in [Start, Join] {
        clock.press_for(expected, &bo, "h1", "12").unwrap();
    }
    clock.press_for(Start, &ada, "h2", "12").unwrap();
    assert_eq!((&*clock.crew(&ada), &*clock.is_for(&ada)), ("1* 3", "h2"));
    clock.press_for(Join, &ada, "h1", "12").unwrap();
    assert_eq!((&*clock.crew(&bo), &*clock.crew(&cy)), ("2* 1", "3*"));

    // Whoever was removed is told that first, and of a limit only after this.
    clock
        .change(|hub, now| hub.remove("a2", "a1", now))
        .unwrap();
    assert_eq!(
        refusal(clock.press_for(Start, &ada, "h1", "12")),
        "not_allowed"
    );
    for _ in 0..9 {
        clock.press_for(Join, &cy, "h1", "123").unwrap();
        clock.change(|hub, now| hub.leave("a3", now));
    }
    clock.press_for(Join, &cy, "h1", "123").unwrap();
    clock.change(|hub, now| hub.leave("a3", now));
    assert_eq!(clock.press_for(Start, &cy, "h1", "123"), changed);
    let refused = clock.press_for(Join, &cy, "h1", "123");
    assert_eq!(refused, Err(Problem::RateLimited(10)));
}

#[test]
fn a_party_is_for_ten_hauls_at_most() {
    let mut clock = Clock::new();
    let ada = app(1);
    let _stream = clock.open(&ada);
    for number in 0..10 {
        clock.press(&ada, &format!("h{number}"), "1").unwrap();
        clock.wait(10 * SECOND);
    }
    let before = clock.party(&ada);
    assert_eq!(before.hauls.len(), 10);
    // However often it is tried: a refusal uses up nothing.
    for _ in 0..20 {
        assert_eq!(refusal(clock.press(&ada, "more", "1")), "not_allowed");
    }
    assert_eq!(clock.party(&ada), before);
    clock.change(|hub, now| hub.leave("a1", now));
    clock.press(&ada, "more", "1").unwrap();
}

#[test]
fn who_was_removed_needs_the_new_code_before_the_button_works_again() {
    let mut clock = Clock::new();
    let [ada, bo, cy] = [app(1), app(2), app(3)];
    let _streams = [&ada, &bo, &cy].map(|who| clock.open(who));
    clock.press(&ada, "h1", "123").unwrap();
    clock.press(&ada, "h2", "123").unwrap();
    // Whoever left by themselves can come back.
    clock.press(&bo, "h1", "123").unwrap();
    clock.change(|hub, now| hub.leave("a2", now));
    clock.press(&bo, "h1", "123").unwrap();
    clock.press(&cy, "h1", "123").unwrap();
    clock
        .change(|hub, now| hub.remove("a1", "a2", now))
        .unwrap();
    // Not by another haul of the same party either, nor once somebody else leads.
    for haul in ["h1", "h2"] {
        let refused = clock.press(&bo, haul, "123").unwrap_err();
        assert!(refused.describe().2.contains("removed you"), "{refused:?}");
    }
    clock.change(|hub, _| hub.lead("a1", "a3")).unwrap();
    assert_eq!(refusal(clock.press(&bo, "h1", "123")), "not_allowed");
    // They still have a part, so they are told what everybody with one is.
    assert_eq!(clock.haul_parties(&bo), "h1:2 h2:2");
    // Another haul is another matter.
    clock.press(&bo, "h3", "2").unwrap();

    let code = clock.party(&ada).code;
    clock.join(&bo, &code).unwrap();
    clock.change(|hub, now| hub.leave("a2", now));
    clock.press(&bo, "h2", "123").unwrap();
    assert_eq!(clock.crew(&ada), "1 3* 2");

    // It is forgotten with the party.
    clock
        .change(|hub, now| hub.remove("a3", "a2", now))
        .unwrap();
    clock.change(|hub, now| hub.leave("a1", now));
    clock.change(|hub, now| hub.leave("a3", now));
    clock.press(&bo, "h1", "123").unwrap();
    assert_eq!(clock.crew(&bo), "2*");
}

#[test]
fn a_party_is_no_longer_for_a_haul_that_is_over_but_goes_on() {
    let mut clock = Clock::new();
    let [ada, bo, cy] = [app(1), app(2), app(3)];
    let _streams = [&ada, &bo, &cy].map(|who| clock.open(who));
    for haul in ["h1", "h2"] {
        clock.press(&ada, haul, "123").unwrap();
    }
    clock.press(&bo, "h1", "123").unwrap();
    let code = clock.party(&ada).code;
    clock.hauls_change(&[("h2", "123")]);
    assert_eq!(clock.is_for(&ada), "h2");
    assert_eq!(clock.haul_parties(&cy), "h2:2");
    assert_eq!(
        (clock.party(&ada).code, clock.crew(&bo)),
        (code, "1* 2".into())
    );
    // Whoever loses their part stays, and isn't told as one with a part.
    clock.hauls_change(&[("h2", "13")]);
    assert_eq!(clock.haul_parties(&bo), "");
    assert_eq!((&*clock.crew(&bo), &*clock.is_for(&bo)), ("1* 2", "h2"));
    assert_eq!(clock.haul_parties(&cy), "h2:2");

    // With its last member it ends for all of its hauls.
    clock.change(|hub, now| hub.leave("a1", now));
    assert_eq!(clock.haul_parties(&cy), "h2:1");
    clock.change(|hub, now| hub.leave("a2", now));
    assert_eq!(clock.haul_parties(&cy), "");
    assert!(
        clock.hub.hauls_with_party().is_empty(),
        "nobody looks it up"
    );
    clock.press(&cy, "h2", "13").unwrap();
    assert_eq!(clock.crew(&cy), "3*");
    // Also when the server stops.
    clock.change(|hub, _| hub.close_all());
    assert_eq!(clock.press(&cy, "h2", "13"), Err(Problem::Unavailable));
}

#[test]
fn only_whom_a_haul_concerns_is_told_of_its_party_and_only_how_many() {
    let mut clock = Clock::new();
    // Bo and Cy appear offline.
    let [ada, bo, cy, di, ed] = [app(1), hidden(2), hidden(3), app(4), app(5)];
    let streams = [&ada, &bo, &cy, &di, &ed].map(|who| clock.open(who));
    let _tab = clock.open(&browser(4, 9));
    let own = clock.make(&ed);
    let outside = |clock: &Clock| clock.hub.view("a5").unwrap();
    let before = outside(&clock);
    clock.press(&bo, "h1", "24").unwrap();
    assert_eq!(clock.haul_parties(&di), "h1:1");
    // Cy came by the code: in the party, but the haul doesn't concern him.
    let code = clock.party(&bo).code;
    clock.join(&cy, &code).unwrap();
    assert_eq!((&*clock.haul_parties(&cy), &*clock.is_for(&cy)), ("", "h1"));
    assert_eq!(clock.haul_parties(&di), "h1:2");
    assert_eq!(outside(&clock), before);

    // What happens in the party is no business of those outside, whether or not
    // the haul concerns them.
    let with_a_part = clock.hub.view("a4").unwrap();
    assert_eq!(
        with_a_part.online.len(),
        3,
        "those who hide are not given away"
    );
    assert!(with_a_part.party.is_none());
    clock.make_squad(&bo, "Red");
    clock.share(&cy, "Lorville").unwrap();
    clock.change(|hub, _| hub.lead("a2", "a3")).unwrap();
    // Nor that somebody in it goes offline, who still counts.
    clock.close(&bo, &streams[1]);
    clock.wait(GRACE);
    assert_eq!(clock.crew(&cy), "(2) 3*");
    assert_eq!(clock.hub.view("a4").unwrap(), with_a_part);
    clock.wait(PARTY_PATIENCE);
    assert_eq!(clock.haul_parties(&di), "h1:1");
    assert_eq!(outside(&clock), before);

    // Whoever gets a part is told at once, and whoever loses it no longer.
    clock.hauls_change(&[("h1", "5")]);
    assert_eq!(clock.haul_parties(&di), "");
    assert_eq!(clock.haul_parties(&ed), "h1:1");
    clock.hauls_change(&[("h1", "2")]);
    let after = outside(&clock);
    assert_eq!(State { hauls: 0, ..after }, before);
    assert_eq!(clock.party(&ed).code, own);
}

#[test]
fn the_parties_of_hauls_come_in_an_order_that_tells_nothing() {
    let mut clock = Clock::new();
    let ada = app(1);
    let _stream = clock.open(&ada);
    for (number, haul) in ["h5", "h2", "h7", "h1", "h4", "h3", "h6"]
        .iter()
        .enumerate()
    {
        let by = app(10 + number as u8);
        let concerns = ["a1".to_owned(), by.account.to_string()].into();
        clock
            .change(|hub, now| hub.enter_for_haul(&by, name(&by), haul, concerns, None, now))
            .unwrap();
    }
    assert_eq!(
        clock.haul_parties(&ada),
        "h1:1 h2:1 h3:1 h4:1 h5:1 h6:1 h7:1"
    );
}

#[test]
fn entering_parties_of_hauls_again_and_again_comes_to_an_end() {
    let mut clock = Clock::new();
    let (ada, bo) = (app(1), app(2));
    let _streams = [&ada, &bo].map(|who| clock.open(who));
    clock.press(&ada, "h1", "12").unwrap();
    // Those who are in it already don't use up anything.
    for _ in 0..50 {
        clock.press(&ada, "h1", "12").unwrap();
    }
    clock.press(&ada, "h0", "1").unwrap();
    let started = clock.now;
    let mut entered = 0;
    while clock.now < started + 600 * SECOND {
        match clock.press(&bo, "h1", "12") {
            Ok(()) => {
                entered += 1;
                clock.change(|hub, now| hub.leave("a2", now));
            }
            Err(refused) => {
                assert!(
                    matches!(refused, Problem::RateLimited(1..=10)),
                    "{refused:?}"
                );
                clock.wait(SECOND);
            }
        }
    }
    assert!((68..=71).contains(&entered), "{entered}");
    // Starting one and bringing one's own along count as well.
    for start in [true, false] {
        clock.wait(200 * SECOND);
        for number in 0..10 {
            if start {
                clock.change(|hub, now| hub.leave("a2", now));
            }
            clock.press(&bo, &format!("{start}{number}"), "2").unwrap();
            let is_first = clock.party(&bo).hauls.len() == 1;
            assert!(is_first == start || number == 0);
        }
        let before = clock.party(&bo);
        assert_eq!(clock.press(&bo, "h1", "12"), Err(Problem::RateLimited(10)));
        assert_eq!(clock.party(&bo), before);
        clock.change(|hub, now| hub.leave("a2", now));
    }
    clock.press(&ada, "h2", "12").unwrap();
    clock.wait(200 * SECOND);
    assert!(clock.hub.haul_parties.left.is_empty());
}

#[test]
fn a_full_party_of_a_haul_takes_nobody_else() {
    let mut clock = Clock::new();
    clock.press(&app(1), "h1", "12").unwrap();
    let code = clock.party(&app(1)).code;
    for number in 10..10 + PARTY_SIZE as u8 - 1 {
        clock.join(&app(number), &code).unwrap();
    }
    let own = clock.make(&app(2));
    for _ in 0..20 {
        assert_eq!(refusal(clock.press(&app(2), "h1", "12")), "not_allowed");
    }
    assert_eq!(clock.party(&app(2)).code, own);
    clock.change(|hub, now| hub.leave("a10", now));
    clock.press(&app(2), "h1", "12").unwrap();
}

#[test]
fn news_of_the_party_of_a_haul_does_not_wait() {
    let mut clock = Clock::new();
    let (ada, bo) = (app(1), app(2));
    let _streams = [&ada, &bo].map(|who| clock.open(who));
    let mut told = clock.hub.view("a1").unwrap();
    let mut may_wait = |clock: &Clock| {
        let state = clock.hub.view("a1").unwrap();
        assert_ne!(state, told);
        let may_wait = state.may_wait(&told);
        told = state;
        may_wait
    };
    clock.press(&bo, "h1", "12").unwrap();
    assert!(!may_wait(&clock), "a party");
    clock.hauls_change(&[("h1", "12")]);
    assert!(may_wait(&clock), "nothing that concerns the reader");
    clock.press(&ada, "h1", "12").unwrap();
    assert!(!may_wait(&clock), "in it");
    clock.hauls_change(&[("h1", "2")]);
    assert!(!may_wait(&clock), "no part any more");
    clock.hauls_change(&[]);
    assert!(!may_wait(&clock), "the haul is over");
}

/// How somebody in the party of `who` is doing, as far as `who` was not `told`.
fn news(clock: &Clock, who: &Who, told: &mut ToldVitals) -> Option<serde_json::Value> {
    let known = clock.hub.view(&who.account)?.known();
    let news = clock.hub.vitals_for(&who.account, told, &known)?;
    told.add(&news, &known);
    Some(serde_json::to_value(news).unwrap()["members"].take())
}

fn healthy(health: u32) -> Option<Vitals> {
    serde_json::from_value(json!({ "player": { "health": health } })).unwrap()
}

#[test]
fn how_somebody_is_doing_is_only_known_while_word_of_it_comes() {
    let mut clock = Clock::new();
    let [ada, bo] = [app(1), app(2)];
    let _streams = [&ada, &bo].map(|who| clock.open(who));
    let code = clock.make(&ada);
    clock.join(&bo, &code).unwrap();
    let mut told = ToldVitals::default();
    let share = |clock: &mut Clock, health| {
        let now = clock.now;
        clock.hub.share_vitals(&bo.session, healthy(health), now)
    };
    share(&mut clock, 50).unwrap();
    let shown = json!({ "a2": { "player": { "health": 50 } } });
    assert_eq!(news(&clock, &ada, &mut told), Some(shown));
    // The clean-up knows when to look, and each word puts it off.
    assert_eq!(clock.hub.next(), Some(clock.now + SECOND * 20));
    for _ in 0..5 {
        clock.wait(SECOND * 19);
        share(&mut clock, 50).unwrap();
        assert_eq!(clock.hub.next(), Some(clock.now + SECOND * 20));
        assert_eq!(news(&clock, &ada, &mut told), None);
    }
    clock.wait(SECOND * 20 - Duration::from_millis(1));
    assert_eq!(news(&clock, &ada, &mut told), None);
    clock.wait(Duration::from_millis(1));
    assert_eq!(news(&clock, &ada, &mut told), Some(json!({ "a2": null })));
    assert!(clock.hub.next().unwrap() > clock.now + SECOND * 20);
    // It is back with the next word, even the same.
    share(&mut clock, 50).unwrap();
    assert!(news(&clock, &ada, &mut told).is_some());
}

#[test]
fn saying_the_same_again_does_not_use_up_what_a_change_needs() {
    let mut clock = Clock::new();
    let ada = app(1);
    let _stream = clock.open(&ada);
    clock.make(&ada);
    let share = |clock: &mut Clock, health| {
        let now = clock.now;
        clock.hub.share_vitals(&ada.session, healthy(health), now)
    };
    for _ in 0..100 {
        share(&mut clock, 0).unwrap();
    }
    // The first of these ten was the one that was repeated.
    for health in 1..10 {
        share(&mut clock, health).unwrap();
    }
    assert_eq!(share(&mut clock, 10), Err(Problem::RateLimited(1)));
    // Even now it can be said that it is still so. What was refused can't.
    share(&mut clock, 9).unwrap();
    clock.wait(SECOND);
    share(&mut clock, 10).unwrap();
}
