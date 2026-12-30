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
