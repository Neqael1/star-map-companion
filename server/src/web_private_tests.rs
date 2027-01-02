//! Accounts with a username and a password: signing in to the app and in a
//! browser, guessing, and forgotten passwords.

#[path = "web_private_live_tests.rs"]
mod live;

use super::*;
use crate::passwords::Password;

const WEB: &str = "__Host-star-map-web";
const ATTEMPT: &str = "__Host-star-map-sign-in";
const KNOWN: &str = "__Host-star-map-known";
/// What a browser sends along for a script on our own page.
const OWN: [(&str, &str); 3] = [
    ("x-star-map-api", "1"),
    ("origin", PUBLIC_URL),
    ("sec-fetch-site", "same-origin"),
];
const SECRET: &str = " Größe 12, bitte!  ";
const OTHER: &str = "correct horse battery";
const PAGES: [&str; 4] = [
    "/v1/web/private/sign-in",
    "/v1/web/private/account",
    "/v1/web/private/reset",
    "/v1/web/private/password",
];

/// What the page the app opened sends back of its address.
fn app() -> Value {
    json!({ "port": PORT, "state": STATE, "challenge": secrets::challenge(VERIFIER) })
}

fn cookie_of(answer: &Answer, name: &str) -> Option<String> {
    let cookies = answer.headers.get_all("set-cookie").iter();
    let mut cookies = cookies.filter_map(|cookie| {
        let (cookie, _) = cookie.to_str().unwrap().split_once("; ").unwrap();
        Some(cookie.strip_prefix(name)?.strip_prefix('=')?.to_owned())
    });
    cookies.next()
}

impl Community {
    async fn private() -> Self {
        Self::set_up("Test", "on", "on").await
    }

    /// Send something as a script on our page does, from a browser with `web`.
    async fn post(&self, path: &str, web: &str, body: Value) -> Answer {
        let cookie = format!("{WEB}={web}");
        let headers = [&OWN[..], &[("cookie", &cookie)]].concat();
        self.send("POST", path, &headers, Some(body)).await
    }

    async fn get_page(&self, path: &str, web: &str) -> Answer {
        let cookie = format!("{WEB}={web}");
        let headers = [&OWN[..], &[("cookie", &cookie)]].concat();
        self.send("GET", path, &headers, None).await
    }

    async fn create(&self, name: &str, invite: Option<&str>) -> Answer {
        let body = json!({ "username": name, "password": SECRET, "invite": invite });
        self.post("/v1/web/private/account", "", body).await
    }

    async fn log_in(&self, name: &str, password: &str) -> Answer {
        let body = json!({ "username": name, "password": password });
        self.post("/v1/web/private/sign-in", "", body).await
    }

    /// Returns the cookie of somebody new.
    async fn joined(&self, name: &str, invite: &str) -> String {
        let answer = self.create(name, Some(invite)).await;
        assert_eq!(answer.json(), json!({ "url": "/?joined=1" }));
        cookie_of(&answer, WEB).unwrap()
    }

    async fn is_in(&self, web: &str) -> bool {
        self.get_page("/v1/me", web).await.status == StatusCode::OK
    }

    async fn has(&self, token: &str) -> bool {
        self.api("GET", "/v1/me", token, None).await.status == StatusCode::OK
    }

    async fn id_of(&self, web: &str) -> String {
        let me = self.get_page("/v1/me", web).await.json();
        me["id"].as_str().unwrap().to_owned()
    }

    /// Fill a form on the page the app opened. Returns the code for the app.
    async fn for_app(&self, form: &str, name: &str, password: &str) -> Answer {
        let body = json!({ "username": name, "password": password, "app": app() });
        self.post(&format!("/v1/web/private/{form}"), "", body)
            .await
    }

    async fn code_for_app(&self, form: &str, name: &str) -> String {
        let answer = self.for_app(form, name, SECRET).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        assert_eq!(cookie_of(&answer, WEB), None);
        let url = answer.json()["url"].as_str().unwrap().to_owned();
        let start = format!("http://127.0.0.1:{PORT}/signed-in?code=");
        assert!(url.starts_with(&start), "{url}");
        let fields = fields(&url);
        assert_eq!(fields.len(), 3);
        assert_eq!((&*fields["state"], &*fields["iss"]), (STATE, PUBLIC_URL));
        fields["code"].clone()
    }

    async fn token_for(&self, name: &str) -> String {
        let code = self.code_for_app("sign-in", name).await;
        let answer = self.finish(&code, None).await;
        answer.json()["token"].as_str().unwrap().to_owned()
    }

    async fn reset_link(&self, by: &str, id: &str) -> Answer {
        let path = format!("/v1/accounts/{id}/password-reset");
        self.api("POST", &path, by, None).await
    }

    /// The code in a new link for this account.
    async fn reset_code(&self, by: &str, id: &str) -> String {
        let answer = self.reset_link(by, id).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        let link = answer.json()["link"].as_str().unwrap().to_owned();
        let code = link.strip_prefix("https://starmap.example.org/reset/");
        code.unwrap().to_owned()
    }

    async fn use_reset(&self, code: &str, password: &str) -> Answer {
        let body = json!({ "code": code, "password": password });
        self.post("/v1/web/private/reset", "", body).await
    }

    async fn uses_left(&self, owner: &str) -> Vec<u64> {
        let invites = self.api("GET", "/v1/invites", owner, None).await.json();
        let invites = invites["invites"].as_array().unwrap().iter();
        invites
            .map(|invite| invite["uses_left"].as_u64().unwrap())
            .collect()
    }

    async fn guess(&self, from: &str, name: &str, password: &str) -> u16 {
        let body = json!({ "username": name, "password": password });
        let answer = self.send_from(from, "POST", PAGES[0], &OWN, Some(body));
        answer.await.status.as_u16()
    }

    /// Sign in from a browser that has this cookie to be known by.
    async fn log_in_known(&self, known: &str, name: &str, password: &str) -> Answer {
        let cookie = format!("{KNOWN}={known}");
        let headers = [&OWN[..], &[("cookie", &cookie)]].concat();
        let body = json!({ "username": name, "password": password });
        self.send_from("5.5.5.5", "POST", PAGES[0], &headers, Some(body))
            .await
    }

    fn limit_guesses(&mut self, client: Rate, together: Rate) {
        Arc::get_mut(&mut self.app).unwrap().guesses = Guesses::with(client, together);
    }
}

/// The form of an answer to the page, in the words the app and page rely on.
fn told(answer: &Answer) -> (u16, String) {
    let error = answer.json()["error"].as_str().unwrap_or("").to_owned();
    (answer.status.as_u16(), error)
}

#[tokio::test]
async fn somebody_joins_and_signs_in_without_discord() {
    let community = Community::private().await;
    let owner = community.joined("Ada.L", &community.owner_link).await;
    let me = community.get_page("/v1/me", &owner).await.json();
    assert_eq!(
        (&me["name"], &me["role"]),
        (&json!("Ada.L"), &json!("owner"))
    );
    assert_eq!(me["sign_in"], "private");
    let accounts = community.get_page("/v1/accounts", &owner).await;
    assert!(!accounts.text.contains("private"), "{}", accounts.text);

    // In any case, with the space a phone adds, and with a new cookie each time.
    for name in ["Ada.L", "ada.l", " ADA.L "] {
        let answer = community.log_in(name, SECRET).await;
        assert_eq!(answer.json(), json!({ "url": "/" }));
        let cookie = answer.header("set-cookie");
        assert!(cookie.ends_with("; Path=/; Max-Age=604800; HttpOnly; Secure; SameSite=Strict"));
        assert_ne!(cookie_of(&answer, WEB).unwrap(), owner);
    }
    // Nothing about the password is altered.
    for wrong in [SECRET.trim(), &SECRET.to_uppercase(), ""] {
        let answer = community.log_in("Ada.L", wrong).await;
        assert_eq!(told(&answer), (403, "wrong_password".into()));
    }
    assert_eq!(community.discord.access(), (0, 0));
}

#[tokio::test]
async fn the_app_signs_in_and_joins_with_a_password_as_with_discord() {
    let community = Community::private().await;
    let code = community.code_for_app("account", "Ada").await;
    // The app has the invite. It is asked for one like anybody else.
    community
        .finish(&code, None)
        .await
        .is_error(403, "invite_required");
    community
        .finish(&code, Some("000000000000"))
        .await
        .is_error(403, "invite_invalid");
    let answer = community.finish(&code, Some(&community.owner_link)).await;
    let body = answer.json();
    assert_eq!(
        (&body["account"]["name"], &body["account"]["role"]),
        (&json!("Ada"), &json!("owner"))
    );
    // Just what the app got before there were private accounts.
    assert_eq!(body["account"].as_object().unwrap().len(), 5);
    community
        .finish(&code, None)
        .await
        .is_error(400, "code_invalid");

    let token = community.token_for("ada").await;
    let me = community.api("GET", "/v1/me", &token, None).await.json();
    assert_eq!(
        (&me["id"], &me["sign_in"]),
        (&body["account"]["id"], &json!("private"))
    );
    // An invite doesn't matter to a member, and isn't used up.
    let link = community.new_link(&token, 1).await;
    let code = community.code_for_app("sign-in", "Ada").await;
    let answer = community.finish(&code, Some(&link)).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(community.uses_left(&token).await, [1]);
}

#[tokio::test]
async fn codes_for_the_app_are_as_strict_as_with_discord() {
    let community = Community::private().await;
    let link = community.owner_link.clone();
    community.joined("Ada", &link).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 5).await;
    for (form, name) in [("account", "Bob"), ("sign-in", "Ada")] {
        // A thief has one guess at the verifier.
        let code = community.code_for_app(form, name).await;
        let body = json!({ "code": code, "verifier": STATE, "invite": link });
        let answer = community.api("POST", "/v1/session", "", Some(body)).await;
        answer.is_error(400, "code_invalid");
        let answer = community.finish(&code, Some(&link)).await;
        answer.is_error(400, "code_invalid");
        // And the app a minute.
        let code = community.code_for_app(form, name).await;
        community.skip(FIRST_USE);
        let answer = community.finish(&code, Some(&link)).await;
        answer.is_error(400, "code_invalid");
    }
    let code = community.code_for_app("account", "Bob").await;
    let answer = community.finish(&code, None).await;
    answer.is_error(403, "invite_required");
    community.skip(PATIENCE);
    let answer = community.finish(&code, Some(&link)).await;
    answer.is_error(400, "code_invalid");

    // The page gives back only an address that the app could have asked for.
    for (key, wrong) in [
        ("port", json!(80)),
        ("port", json!(65536)),
        ("port", json!("4173")),
        ("state", json!("x&iss=https://evil.example")),
        ("challenge", json!("")),
    ] {
        let mut app = app();
        app[key] = wrong;
        for path in &PAGES[..2] {
            let body = json!({ "username": "Ada", "password": SECRET, "app": app });
            let answer = community.post(path, "", body).await;
            answer.is_error(400, "bad_request");
        }
        let body = json!({ "app": app });
        let answer = community.post("/v1/web/sign-in", "", body).await;
        answer.is_error(400, "bad_request");
    }
}

/// The page is in between now, and nothing else is different.
#[tokio::test]
async fn discord_still_works_from_the_page_and_the_app() {
    let community = Community::private().await;
    let (token, id) = community
        .sign_in(user(0), Some(&community.owner_link))
        .await;
    let me = community.api("GET", "/v1/me", &token, None).await.json();
    assert_eq!(me["sign_in"], "discord");

    let answer = community
        .post("/v1/web/sign-in", "", json!({ "invite": null }))
        .await;
    let attempt = cookie_of(&answer, ATTEMPT).unwrap();
    let url = answer.json()["url"].as_str().unwrap().to_owned();
    let back = community.discord.agree(&url, user(0));
    let answer = community
        .come_back(&back, &format!("{ATTEMPT}={attempt}"))
        .await;
    assert_eq!(answer.header("location"), "/");
    assert_eq!(community.id_of(&cookie_of(&answer, WEB).unwrap()).await, id);
    // What goes wrong at Discord still gets to the app.
    let (discord, cookie) = community.open().await;
    let state = &fields(&discord)["state"];
    let back = format!("{PUBLIC_URL}/v1/discord/callback?error=access_denied&state={state}");
    let answer = community.come_back(&back, &cookie).await;
    assert!(answer.header("location").contains("?error=cancelled&"));
}

#[tokio::test]
async fn the_page_for_the_app_says_the_same_whatever_its_address() {
    for portal in ["on", "off"] {
        let community = Community::set_up("A <b> {title}", portal, "on").await;
        let challenge = secrets::challenge(VERIFIER);
        let path =
            |port, state| format!("/v1/sign-in?port={port}&state={state}&challenge={challenge}");
        let page = community.send("GET", &path(4173, STATE), &[], None).await;
        page.is_page(200);
        assert!(page.text.contains("A &lt;b&gt; {title}"));
        assert!(!page.text.contains(STATE) && !page.headers.contains_key("set-cookie"));
        let other = community
            .send("GET", &path(5000, VERIFIER), &[], None)
            .await;
        assert_eq!((other.status, other.text), (page.status, page.text));
        community
            .send("GET", &path(80, STATE), &[], None)
            .await
            .is_page(400);
        // Nor does the page for a new password tell anything about its link.
        let reset = community.send("GET", "/reset/x", &[], None).await;
        reset.is_page(200);
        for code in [STATE, "%00", "%3Cscript%3E"] {
            let path = format!("/reset/{code}");
            let other = community.send("GET", &path, &[], None).await;
            assert_eq!((other.status, &other.text), (reset.status, &reset.text));
        }
        for file in [
            "/sign-in.js",
            "/reset.js",
            "/private-account.js",
            "/portal.css",
            "/fonts/barlow-400.woff2",
        ] {
            let answer = community.send("GET", file, &[], None).await;
            assert_eq!(answer.status, StatusCode::OK, "{file}");
        }
        for file in [
            "/",
            "/portal.js",
            "/community-panel.js",
            "/hauls.js",
            "/haul-text.js",
            "/operations-panel.js",
            "/operation-text.js",
        ] {
            let there = community.send("GET", file, &[], None).await.status == StatusCode::OK;
            assert_eq!(there, portal == "on", "{file}");
        }
    }
}

#[tokio::test]
async fn turned_off_nothing_of_it_is_there_and_accounts_wait() {
    let on = Community::private().await;
    let link = on.owner_link.clone();
    on.joined("Ada", &link).await;
    let owner = on.token_for("Ada").await;
    let link = on.new_link(&owner, 2).await;
    let bob = on.id_of(&on.joined("Bob", &link).await).await;

    // The same data, after a restart with the setting changed.
    let restart = async |private| {
        let mut other = Community::set_up("Test", "on", private).await;
        let database = Database::open(&on.folder.0, unix_time()).unwrap();
        Arc::get_mut(&mut other.app).unwrap().store = Store::new(database);
        other
    };
    let off = restart("off").await;
    for path in PAGES {
        let body = json!({ "username": "Ada", "password": SECRET, "app": app() });
        off.post(path, "", body).await.is_error(404, "not_found");
    }
    // Whatever is there for the app means nothing, as before.
    for nothing in [app(), json!(5), json!({ "port": "x" })] {
        let body = json!({ "app": nothing });
        let answer = off.post("/v1/web/sign-in", "", body).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    }
    for path in ["/reset/x", "/sign-in.js", "/reset.js"] {
        let answer = off.send("GET", path, &[], None).await;
        answer.is_error(404, "not_found");
    }
    // Straight to Discord, as before.
    let challenge = secrets::challenge(VERIFIER);
    let path = format!("/v1/sign-in?port={PORT}&state={STATE}&challenge={challenge}");
    let answer = off.send("GET", &path, &[], None).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    let answer = off.reset_link(&owner, &bob).await;
    answer.is_error(404, "not_found");
    let can = |answer: &Answer| answer.json()["accounts"][1]["can"].clone();
    let list = off.api("GET", "/v1/accounts", &owner, None).await;
    assert_eq!(can(&list), json!(["remove", "rank", "make_owner"]));
    let page = off.send("GET", "/", &[], None).await;
    assert!(
        page.text
            .contains("name=\"private-accounts\" content=\"off\"")
    );

    let again = restart("on").await;
    let answer = again.log_in("Bob", SECRET).await;
    assert_eq!(answer.status, StatusCode::OK);
    let list = again.api("GET", "/v1/accounts", &owner, None).await;
    let all = json!(["remove", "rank", "make_owner", "reset_password"]);
    assert_eq!(can(&list), all);
}

#[tokio::test]
async fn without_the_portal_only_the_app_can_be_signed_in() {
    let community = Community::set_up("Test", "off", "on").await;
    let link = community.owner_link.clone();
    for (path, body) in [
        (
            PAGES[0],
            json!({ "username": "Ada", "password": SECRET, "invite": link }),
        ),
        (
            PAGES[1],
            json!({ "username": "Ada", "password": SECRET, "invite": link }),
        ),
        (PAGES[3], json!({ "current": SECRET, "new": OTHER })),
        ("/v1/web/sign-in", json!({ "invite": link })),
    ] {
        let answer = community.post(path, "", body).await;
        answer.is_error(404, "not_found");
        assert!(!answer.headers.contains_key("set-cookie"));
    }
    let code = community.code_for_app("account", "Ada").await;
    let answer = community.finish(&code, Some(&link)).await;
    let owner = answer.json()["token"].as_str().unwrap().to_owned();
    let link = community.new_link(&owner, 2).await;
    let (discord, _) = community.sign_in(user(1), Some(&link)).await;
    assert!(community.has(&discord).await);

    // A link for a new password works, or nobody could be helped. There is no
    // page to be signed in to afterwards.
    let code = community.code_for_app("account", "Bob").await;
    let answer = community.finish(&code, Some(&link)).await;
    let id = answer.json()["account"]["id"].as_str().unwrap().to_owned();
    let code = community.reset_code(&owner, &id).await;
    let answer = community.use_reset(&code, OTHER).await;
    assert_eq!(answer.json(), json!({ "url": null, "username": "Bob" }));
    assert_eq!(cookie_of(&answer, WEB), None);
    let answer = community.for_app("sign-in", "Bob", OTHER).await;
    assert_eq!(answer.status, StatusCode::OK);
}

/// Whoever asks can't tell from the answer, nor from what is done for it.
#[tokio::test]
async fn an_unknown_username_looks_like_a_wrong_password() {
    let mut community = Community::private().await;
    community.joined("Ada", &community.owner_link).await;
    let few = Rate {
        burst: 3.0,
        per_second: 0.001,
    };
    community.limit_guesses(few, few);
    let ask = async |name: &str, from: &str| {
        let body = json!({ "username": name, "password": OTHER });
        let answer = community
            .send_from(from, "POST", PAGES[0], &OWN, Some(body))
            .await;
        (answer.status, answer.text, answer.headers)
    };
    for _ in 0..3 {
        let known = ask("ada", "7.7.7.7").await;
        assert_eq!(known.0, StatusCode::FORBIDDEN);
        assert_eq!(known, ask("nobody", "7.7.7.7").await);
        assert_eq!(known, ask("<not a name>", "7.7.7.7").await);
    }
    let known = ask("ada", "7.7.7.7").await;
    assert_eq!(known.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(known, ask("nobody", "7.7.7.7").await);
}

#[tokio::test]
async fn both_kinds_of_username_wait_for_the_same_work() {
    let community = Community::private().await;
    community.joined("Ada", &community.owner_link).await;
    // While there is no room for hashing, neither gets an answer about it.
    let full = community.app.hashing.fill();
    for name in ["Ada", "nobody"] {
        let answer = community.log_in(name, OTHER).await;
        answer.is_error(503, "unavailable");
    }
    drop(full);
    let answer = community.log_in("Ada", SECRET).await;
    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn guessing_is_limited_for_a_while_and_ends_no_session() {
    let mut community = Community::private().await;
    let web = community.joined("Ada", &community.owner_link).await;
    let token = community.token_for("Ada").await;
    let slow = |burst| Rate {
        burst,
        per_second: 0.001,
    };
    community.limit_guesses(slow(2.0), slow(4.0));
    // Right ones never count.
    for _ in 0..3 {
        assert_eq!(community.guess("1.1.1.1", "Ada", SECRET).await, 200);
    }
    for (from, name, password, status) in [
        ("1.1.1.1", "Ada", OTHER, 403),
        // Another way to write the name doesn't help.
        ("1.1.1.1", " ADA ", OTHER, 403),
        ("1.1.1.1", "ada", OTHER, 429),
        ("1.1.1.1", "Ada", SECRET, 429),
        ("1.1.1.1", "Bob", OTHER, 403),
        ("2.2.2.2", "Ada", OTHER, 403),
        ("2.2.2.2", "Ada", SECRET, 200),
        ("2.2.2.2", "Ada", OTHER, 403),
        // Now it was enough from everybody together.
        ("3.3.3.3", "Ada", SECRET, 429),
        ("3.3.3.3", "Bob", OTHER, 403),
    ] {
        let answer = community.guess(from, name, password).await;
        assert_eq!(answer, status, "{from} {name} {password}");
    }
    // Those who are signed in don't notice, and can change the password.
    assert!(community.is_in(&web).await && community.has(&token).await);
    let body = json!({ "current": SECRET, "new": OTHER });
    let answer = community.post(PAGES[3], &web, body).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);

    // It comes back by itself.
    let quick = Rate {
        burst: 1.0,
        per_second: 0.5,
    };
    community.limit_guesses(quick, quick);
    assert_eq!(community.guess("1.1.1.1", "Ada", SECRET).await, 403);
    let answer = community.log_in("Ada", OTHER).await;
    answer.is_error(429, "rate_limited");
    assert!(["1", "2"].contains(&answer.header("retry-after")));
    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert_eq!(community.guess("1.1.1.1", "Ada", OTHER).await, 200);
}

/// The allowance is taken before the work, so asking at once doesn't help.
#[tokio::test]
async fn guesses_at_the_same_time_all_count() {
    let mut community = Community::private().await;
    community.joined("Ada", &community.owner_link).await;
    let rate = |burst| Rate {
        burst,
        per_second: 0.001,
    };
    community.limit_guesses(rate(2.0), rate(4.0));
    let guess = || community.guess("1.1.1.1", "Ada", OTHER);
    let answers = tokio::join!(guess(), guess(), guess(), guess(), guess(), guess());
    let mut answers: [u16; 6] = answers.into();
    answers.sort();
    assert_eq!(answers, [403, 403, 429, 429, 429, 429]);
}

#[tokio::test]
async fn a_taken_username_is_only_told_to_who_has_a_working_invite() {
    let community = Community::private().await;
    community.joined("Ada", &community.owner_link).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 2).await;
    for name in ["Ada", "Nobody"] {
        for none in [None, Some(""), Some(" ")] {
            let answer = community.create(name, none).await;
            assert_eq!(told(&answer), (403, "invite_required".into()));
        }
        let answer = community.create(name, Some("000000000000")).await;
        assert_eq!(told(&answer), (403, "invite_invalid".into()));
        // On the page for the app there is no invite, so nothing is told.
        community.code_for_app("account", name).await;
    }
    for name in ["Ada", "ADA", " ada "] {
        let answer = community.create(name, Some(&link)).await;
        assert_eq!(told(&answer), (409, "username_taken".into()));
        assert!(!answer.headers.contains_key("set-cookie"));
    }

    // The app hears of it when it brings the invite, and starts again.
    let code = community.code_for_app("account", "aDa").await;
    let answer = community.finish(&code, Some("000000000000")).await;
    answer.is_error(403, "invite_invalid");
    let answer = community.finish(&code, Some(&link)).await;
    answer.is_error(409, "username_taken");
    let message = answer.json()["message"].as_str().unwrap().to_owned();
    assert!(message.contains("Start again") && message.len() < 300);
    let answer = community.finish(&code, Some(&link)).await;
    answer.is_error(400, "code_invalid");
    assert_eq!(community.uses_left(&owner).await, [2]);

    // Of two who want the same name, one gets it, and one use is gone.
    let first = community.code_for_app("account", "Bob").await;
    let second = community.code_for_app("account", "BOB").await;
    let answer = community.finish(&first, Some(&link)).await;
    assert_eq!(answer.json()["account"]["name"], "Bob");
    let answer = community.finish(&second, Some(&link)).await;
    answer.is_error(409, "username_taken");
    assert_eq!(community.uses_left(&owner).await, [1]);
}

#[tokio::test]
async fn usernames_and_passwords_have_rules_that_are_explained() {
    let community = Community::private().await;
    let link = community.owner_link.clone();
    let refused = async |name: &str, password: &str, why: &str| {
        for app in [Value::Null, app()] {
            let body = json!({
                "username": name, "password": password, "invite": link, "app": app,
            });
            let answer = community.post(PAGES[1], "", body).await;
            answer.is_error(400, "bad_request");
            let message = answer.json()["message"].as_str().unwrap().to_owned();
            assert!(message.contains(why), "{name}, {password}: {message}");
        }
    };
    let long = "a".repeat(25);
    for name in [
        "",
        "ab",
        &long,
        "_ada",
        ".ada",
        "-ada",
        "a da",
        "adä",
        "ada@b",
        "ada\u{200b}",
        "аda",
        "private:x",
    ] {
        refused(name, OTHER, "A username has 3 to 24").await;
    }
    for (password, why) in [
        ("short one", "10 to 128"),
        ("ééééééééé", "10 to 128"),
        (&*"ab".repeat(65), "10 to 128"),
        ("my name is ADA!", "contain your username"),
        ("aaaaaaaaaaaa", "over and over"),
        ("🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀", "over and over"),
        ("Password123", "easy to guess"),
        ("1234567890", "easy to guess"),
        ("Password1!", "easy to guess"),
        ("qwerty1234", "easy to guess"),
    ] {
        refused("Ada", password, why).await;
    }
    let long = "🚀é1 ñß😀x".repeat(16);
    let body = json!({ "username": "Ada", "password": long, "invite": link });
    let answer = community.post(PAGES[1], "", body).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(community.log_in("Ada", &long).await.status, 200);
    // All of it counts.
    let almost = format!("{}y", &long[..long.len() - 1]);
    assert_eq!(community.log_in("Ada", &almost).await.status, 403);
}

#[tokio::test]
async fn a_changed_password_ends_all_other_sessions() {
    let community = Community::private().await;
    let web = community.joined("Ada", &community.owner_link).await;
    let token = community.token_for("Ada").await;
    let other = cookie_of(&community.log_in("Ada", SECRET).await, WEB).unwrap();
    // On its way to the app with the old password.
    let waiting = community.code_for_app("sign-in", "Ada").await;
    let change = async |web: &str, current: &str, new: &str| {
        let body = json!({ "current": current, "new": new });
        community.post(PAGES[3], web, body).await
    };
    change(&web, OTHER, "something else")
        .await
        .is_error(403, "not_allowed");
    for bad in ["short", "Ada is my name", "aaaaaaaaaa", "password123"] {
        change(&web, SECRET, bad).await.is_error(400, "bad_request");
    }
    change("", SECRET, OTHER).await.is_error(401, "signed_out");
    assert!(community.has(&token).await && community.is_in(&other).await);

    let answer = change(&web, SECRET, OTHER).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert!(community.is_in(&web).await);
    assert!(!community.has(&token).await && !community.is_in(&other).await);
    community
        .finish(&waiting, None)
        .await
        .is_error(400, "code_invalid");
    assert_eq!(community.log_in("Ada", SECRET).await.status, 403);
    assert_eq!(community.log_in("Ada", OTHER).await.status, 200);

    // Those with Discord have none to change.
    let owner = community.for_app("sign-in", "Ada", OTHER).await;
    let code = fields(owner.json()["url"].as_str().unwrap())["code"].clone();
    let owner = community.finish(&code, None).await.json();
    let link = community
        .new_link(owner["token"].as_str().unwrap(), 1)
        .await;
    let answer = community
        .post("/v1/web/sign-in", "", json!({ "invite": link }))
        .await;
    let attempt = format!("{ATTEMPT}={}", cookie_of(&answer, ATTEMPT).unwrap());
    let url = answer.json()["url"].as_str().unwrap().to_owned();
    let back = community.discord.agree(&url, user(1));
    let answer = community.come_back(&back, &attempt).await;
    let discord = cookie_of(&answer, WEB).unwrap();
    change(&discord, SECRET, OTHER)
        .await
        .is_error(403, "not_allowed");
}

#[tokio::test]
async fn an_owners_link_sets_a_new_password_once() {
    let community = Community::private().await;
    community.joined("Ada", &community.owner_link).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 5).await;
    let web = community.joined("Bob", &link).await;
    let (bob, token) = (
        community.id_of(&web).await,
        community.token_for("Bob").await,
    );
    let waiting = community.code_for_app("sign-in", "Bob").await;

    let now = community.app.now();
    let answer = community.reset_link(&owner, &bob).await.json();
    let expires_at = answer["expires_at"].as_u64().unwrap();
    assert!((now + DAY..now + DAY + 60_000).contains(&expires_at));
    assert_eq!(answer.as_object().unwrap().len(), 2);
    // A new link replaces the one before.
    let first = answer["link"].as_str().unwrap().rsplit('/').next().unwrap();
    let code = community.reset_code(&owner, &bob).await;
    let refused = community.use_reset(first, OTHER).await;
    refused.is_error(403, "reset_invalid");
    // Neither opening it nor a password that isn't allowed uses it up.
    let page = community
        .send("GET", &format!("/reset/{code}"), &[], None)
        .await;
    page.is_page(200);
    for bad in ["short", "it is Bob again"] {
        let refused = community.use_reset(&code, bad).await;
        refused.is_error(400, "bad_request");
    }
    assert!(community.is_in(&web).await && community.has(&token).await);

    let answer = community.use_reset(&code, OTHER).await;
    assert_eq!(answer.json(), json!({ "url": "/", "username": "Bob" }));
    let new = cookie_of(&answer, WEB).unwrap();
    assert_eq!(community.id_of(&new).await, bob);
    assert!(!community.is_in(&web).await && !community.has(&token).await);
    let answer = community.finish(&waiting, None).await;
    answer.is_error(400, "code_invalid");
    assert_eq!(community.log_in("Bob", SECRET).await.status, 403);
    assert_eq!(community.log_in("Bob", OTHER).await.status, 200);
    for used in [&code, first, "", STATE] {
        let refused = community.use_reset(used, "yet another one").await;
        refused.is_error(403, "reset_invalid");
    }
    assert!(community.is_in(&new).await);

    // It ends after a day, and with a password changed meanwhile.
    let code = community.reset_code(&owner, &bob).await;
    community.skip(DAY);
    let refused = community.use_reset(&code, SECRET).await;
    refused.is_error(403, "reset_invalid");
    let code = community.reset_code(&owner, &bob).await;
    let body = json!({ "current": OTHER, "new": SECRET });
    let answer = community.post(PAGES[3], &new, body).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let refused = community.use_reset(&code, OTHER).await;
    refused.is_error(403, "reset_invalid");

    let log = community.api("GET", "/v1/log", &owner, None).await.json();
    let entry = &log["entries"][0];
    assert_eq!(
        (&entry["kind"], &entry["actor"], &entry["subject"]),
        (&json!("password_reset_made"), &json!("Ada"), &json!("Bob"))
    );
}

#[tokio::test]
async fn only_owners_make_such_links_and_only_for_members_with_a_password() {
    let community = Community::private().await;
    let ada = community.joined("Ada", &community.owner_link).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 5).await;
    let id = async |name: &str| community.id_of(&community.joined(name, &link).await).await;
    let (officer, member, second) = (id("Olga").await, id("Bob").await, id("Sven").await);
    let (_, discord) = community.sign_in(user(1), Some(&link)).await;
    let put = async |id: &str, what: &str, value: &str| {
        let path = format!("/v1/accounts/{id}/{what}");
        let body = Some(json!({ what: value }));
        let answer = community.api("PUT", &path, &owner, body).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    };
    put(&officer, "rank", "officer").await;
    put(&second, "role", "owner").await;

    let olga = community.token_for("Olga").await;
    let ids = [
        (&*community.id_of(&ada).await, false),
        (&*officer, true),
        (&*member, true),
        (&*second, false),
        (&*discord, false),
    ];
    for (by, may) in [(&owner, true), (&olga, false)] {
        let list = community.api("GET", "/v1/accounts", by, None).await.json();
        for (id, private_member) in ids {
            let accounts = list["accounts"].as_array().unwrap().iter();
            let shown = accounts.clone().find(|account| account["id"] == *id);
            let can = shown.unwrap()["can"].as_array().unwrap();
            let offered = can.contains(&json!("reset_password"));
            let answer = community.reset_link(by, id).await;
            assert_eq!(offered, may && private_member, "{id}");
            if offered {
                assert_eq!(answer.status, StatusCode::OK);
            } else {
                answer.is_error(403, "not_allowed");
            }
        }
    }
    let answer = community.reset_link(&owner, "nobody").await;
    answer.is_error(404, "not_found");
    let answer = community.reset_link(&olga, "nobody").await;
    answer.is_error(403, "not_allowed");
    let answer = community.reset_link(STATE, &member).await;
    answer.is_error(401, "signed_out");
}

#[tokio::test]
async fn a_removed_player_stays_out_and_keeps_the_username() {
    let community = Community::private().await;
    community.joined("Ada", &community.owner_link).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 5).await;
    let web = community.joined("Bob", &link).await;
    let bob = community.id_of(&web).await;
    let waiting = community.code_for_app("sign-in", "Bob").await;
    let code = community.reset_code(&owner, &bob).await;

    let path = format!("/v1/accounts/{bob}");
    let answer = community.api("DELETE", &path, &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert!(!community.is_in(&web).await);
    let owners_link = {
        let now = community.app.now();
        let made = community
            .app
            .store()
            .run(move |database| database.owner_invite(now));
        made.await.unwrap().code
    };
    // Not even with an owner's link, as with Discord: the password is gone.
    let answer = community.finish(&waiting, Some(&owners_link)).await;
    answer.is_error(403, "blocked");
    assert_eq!(community.log_in("Bob", SECRET).await.status, 403);
    let refused = community.use_reset(&code, OTHER).await;
    refused.is_error(403, "reset_invalid");
    for invite in [&link, &owners_link] {
        let answer = community.create("bob", Some(invite)).await;
        answer.is_error(409, "username_taken");
    }
    let list = community.api("GET", "/v1/blocked", &owner, None).await;
    assert_eq!(list.json()["blocked"][0]["name"], "Bob");
    assert!(!list.text.contains("private"));

    // Let back in, they join as somebody new, or somebody else has the name.
    let path = format!("/v1/blocked/{bob}");
    let answer = community.api("DELETE", &path, &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(community.log_in("Bob", SECRET).await.status, 403);
    let web = community.joined("BOB", &link).await;
    assert_ne!(community.id_of(&web).await, bob);

    // Somebody with that name at Discord has nothing to do with it, and who
    // deletes their own account frees the username.
    let named = json!({ "id": "90007", "username": "Cyd", "global_name": null });
    community.sign_in(named, Some(&link)).await;
    let web = community.joined("cyd", &link).await;
    let cookie = format!("{WEB}={web}");
    let headers = [&OWN[..], &[("cookie", &cookie)]].concat();
    let answer = community.send("DELETE", "/v1/me", &headers, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    community.joined("Cyd", &link).await;
}

/// Each condition by itself, on a request that is fine otherwise.
#[tokio::test]
async fn no_other_site_can_use_any_of_it() {
    let community = Community::private().await;
    let web = community.joined("Ada", &community.owner_link).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 5).await;
    let bob = community.id_of(&community.joined("Bob", &link).await).await;
    let code = community.reset_code(&owner, &bob).await;
    let [api, origin, site] = OWN;
    let cookie = format!("{WEB}={web}");
    let bodies = [
        json!({ "username": "Ada", "password": SECRET }),
        json!({ "username": "Eve", "password": SECRET, "invite": link }),
        json!({ "code": code, "password": OTHER }),
        json!({ "current": SECRET, "new": OTHER }),
    ];
    for (path, body) in PAGES.into_iter().zip(&bodies) {
        for wrong in [
            &[api, site][..],
            &[api],
            &[api, site, ("origin", "null")],
            &[api, site, ("origin", "https://other.example.org")],
            &[api, site, origin, origin],
            &[api, origin, ("sec-fetch-site", "same-site")],
            &[api, origin, ("sec-fetch-site", "cross-site")],
            &[api, origin, site, ("authorization", "Bearer x")],
        ] {
            let headers = [wrong, &[("cookie", &*cookie)]].concat();
            let answer = community
                .send("POST", path, &headers, Some(body.clone()))
                .await;
            answer.is_error(403, "not_allowed");
            assert!(!answer.headers.contains_key("set-cookie"));
        }
        // A form on another site can't send this header.
        let headers = [origin, site, ("cookie", &*cookie)];
        let answer = community
            .send("POST", path, &headers, Some(body.clone()))
            .await;
        answer.is_error(400, "bad_request");
        // Nor does a link, whatever is in it.
        let answer = community.get_page(path, &web).await;
        answer.is_error(404, "not_found");
    }
    let path = format!("/v1/accounts/{bob}/password-reset");
    for wrong in [
        [api, site, ("origin", "https://other.example.org")],
        [api, origin, ("sec-fetch-site", "same-site")],
    ] {
        let headers = [&wrong[..], &[("cookie", &*cookie)]].concat();
        let answer = community.send("POST", &path, &headers, None).await;
        answer.is_error(401, "signed_out");
    }
    // Nothing of that was done, and all of it works from our page.
    assert_eq!(community.uses_left(&owner).await, [4]);
    for (path, body) in PAGES.into_iter().zip(bodies) {
        // A sign-in would replace the session that the last one needs.
        let web = if path == PAGES[3] { &*web } else { "" };
        let answer = community.post(path, web, body).await;
        assert!(answer.status.is_success(), "{path}: {}", answer.text);
    }
}

/// A sign-in that replaces one in the same browser ends that one.
#[tokio::test]
async fn a_browser_has_one_session_also_with_passwords() {
    let community = Community::private().await;
    let web = community.joined("Ada", &community.owner_link).await;
    let body = json!({ "username": "Ada", "password": SECRET });
    let answer = community.post(PAGES[0], &web, body).await;
    let second = cookie_of(&answer, WEB).unwrap();
    assert!(!community.is_in(&web).await && community.is_in(&second).await);
    let body = json!({ "username": "Ada", "password": OTHER });
    community.post(PAGES[0], &second, body).await;
    assert!(community.is_in(&second).await);

    // A member who gets an owner's link becomes one with it.
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 1).await;
    community.joined("Bob", &link).await;
    let now = community.app.now();
    let made = community
        .app
        .store()
        .run(move |database| database.owner_invite(now));
    let invite = made.await.unwrap().code;
    let body = json!({ "username": "Bob", "password": SECRET, "invite": invite });
    let answer = community.post(PAGES[0], "", body).await;
    let me = community
        .get_page("/v1/me", &cookie_of(&answer, WEB).unwrap())
        .await;
    assert_eq!(me.json()["role"], "owner");
}

#[tokio::test]
async fn many_sign_ins_are_a_kind_of_request_that_is_limited() {
    let community = Community::private().await;
    for path in PAGES {
        let mut refused = 0;
        for _ in 0..25 {
            let answer = community
                .send_from(&format!("9.9.9.{}", path.len()), "POST", path, &OWN, None)
                .await;
            refused += u32::from(answer.status == StatusCode::TOO_MANY_REQUESTS);
        }
        assert!(refused >= 4, "{path}");
    }
}

#[tokio::test]
async fn neither_passwords_nor_links_are_written_down() {
    let community = Community::private().await;
    let web = community.joined("Ada", &community.owner_link).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 1).await;
    let bob = community.id_of(&community.joined("Bob", &link).await).await;
    let code = community.reset_code(&owner, &bob).await;
    let body = json!({ "current": SECRET, "new": OTHER });
    community.post(PAGES[3], &web, body).await;
    // Also when a request makes no sense, nothing of it is in the answer.
    for body in [
        json!({ "username": "Ada", "password": [OTHER] }),
        json!({ "username": 5, "password": OTHER }),
        json!({ "code": [&code], "password": OTHER }),
        json!({ "current": OTHER, "new": 5 }),
    ] {
        for path in PAGES {
            let answer = community.post(path, &web, body.clone()).await;
            assert!(!answer.text.contains(OTHER) && !answer.text.contains(&code));
        }
    }
    for name in ["community.db", "community.db-wal"] {
        let bytes = std::fs::read(community.folder.0.join(name)).unwrap();
        let has = |part: &str| {
            let mut windows = bytes.windows(part.len());
            windows.any(|window| window == part.as_bytes())
        };
        assert!(!has(SECRET) && !has(OTHER) && !has(&code), "{name}");
    }
}

/// More at once than there is room for get an answer at once, not a long wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crowd_of_sign_ins_is_turned_away_and_does_no_harm() {
    let community = Arc::new(Community::private().await);
    let web = community.joined("Ada", &community.owner_link).await;
    let asking: Vec<_> = (0..100)
        .map(|_| {
            let community = community.clone();
            tokio::spawn(async move { community.log_in("Ada", SECRET).await.status.as_u16() })
        })
        .collect();
    let mut statuses = std::collections::BTreeMap::new();
    for answer in asking {
        *statuses.entry(answer.await.unwrap()).or_insert(0) += 1;
    }
    assert!(statuses[&200] >= 26, "{statuses:?}");
    let others = statuses
        .keys()
        .filter(|status| ![200, 503].contains(status));
    assert_eq!(others.count(), 0, "{statuses:?}");
    // Being turned away is no wrong password.
    assert_eq!(community.log_in("Ada", SECRET).await.status, 200);
    // Of the browsers, the last five stay signed in.
    assert!(!community.is_in(&web).await);
}

#[tokio::test]
async fn a_password_of_an_older_kind_is_hashed_anew() {
    let community = Community::private().await;
    community.joined("Ada", &community.owner_link).await;
    let hash = async || {
        let read = community.app.store().run(|database| {
            let login = database.login_of("ada")?.unwrap();
            Ok((login.account, login.hash))
        });
        read.await.unwrap()
    };
    let (account, current) = hash().await;
    let old = Hashing::weak(&Password::from(SECRET));
    let kept = old.clone();
    let put = community
        .app
        .store()
        .run(move |database| database.replace_hash(&account, &current, &kept));
    put.await.unwrap();
    assert_eq!(community.log_in("Ada", OTHER).await.status, 403);
    assert_eq!(hash().await.1, old);
    community.token_for("Ada").await;
    let newer = hash().await.1;
    assert!(
        newer.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
        "{newer}"
    );
    assert_eq!(community.log_in("Ada", SECRET).await.status, 200);
    assert_eq!(hash().await.1, newer);
}

/// Strangers can use up all the guesses there are for a username. Whoever used
/// the right password in a browser before still gets in there.
#[tokio::test]
async fn guesses_from_elsewhere_dont_keep_a_known_browser_out() {
    let mut community = Community::private().await;
    let answer = community.create("Ada", Some(&community.owner_link)).await;
    let joined = cookie_of(&answer, KNOWN).unwrap();
    let ada = cookie_of(&answer, WEB).unwrap();
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 1).await;
    let answer = community.create("Bob", Some(&link)).await;
    let bobs = cookie_of(&answer, KNOWN).unwrap();

    let none = Rate {
        burst: 2.0,
        per_second: 0.0001,
    };
    community.limit_guesses(none, none);
    assert_eq!(community.guess("1.1.1.1", "Ada", OTHER).await, 403);
    assert_eq!(community.guess("2.2.2.2", "Ada", OTHER).await, 403);
    // It is over for everybody else, and nothing tells them why, not even with a
    // cookie that is made up or belongs to another account.
    let refused = community.log_in("Ada", SECRET).await;
    refused.is_error(429, "rate_limited");
    let long = "x".repeat(5000);
    for known in ["", STATE, &bobs, &long, "%00"] {
        let answer = community.log_in_known(known, "Ada", SECRET).await;
        assert_eq!(
            (answer.status, &answer.text),
            (refused.status, &refused.text)
        );
        assert_eq!(answer.headers, refused.headers);
    }
    let answer = community.log_in_known(&joined, "ADA", SECRET).await;
    assert_eq!(answer.json(), json!({ "url": "/" }));
    let mut cookies = answer.headers.get_all("set-cookie").iter();
    let cookie = cookies.find(|cookie| cookie.to_str().unwrap().starts_with(KNOWN));
    let (cookie, attributes) = cookie.unwrap().to_str().unwrap().split_once("; ").unwrap();
    assert_eq!(
        attributes,
        "Path=/; Max-Age=31536000; HttpOnly; Secure; SameSite=Strict"
    );
    let known = cookie.rsplit('=').next().unwrap();
    // Each secret works for one sign-in.
    assert_ne!(known, joined);
    let answer = community.log_in_known(&joined, "Ada", SECRET).await;
    answer.is_error(429, "rate_limited");

    // It is no password, and nobody is signed in by it.
    for wrong in [OTHER, ""] {
        let answer = community.log_in_known(known, "Ada", wrong).await;
        assert_eq!(told(&answer), (403, "wrong_password".into()));
        assert!(!answer.headers.contains_key("set-cookie"));
    }
    // A thief of the cookie has few guesses too.
    let answer = community.log_in_known(known, "Ada", SECRET).await;
    answer.is_error(429, "rate_limited");
    let cookie = format!("{KNOWN}={known}");
    let headers = [&OWN[..], &[("cookie", &cookie)]].concat();
    let me = community.send("GET", "/v1/me", &headers, None).await;
    me.is_error(401, "signed_out");
    let me = community.api("GET", "/v1/me", known, None).await;
    me.is_error(401, "signed_out");
    assert!(community.is_in(&ada).await);
}

#[tokio::test]
async fn a_new_password_makes_other_browsers_unknown() {
    let mut community = Community::private().await;
    let answer = community.create("Ada", Some(&community.owner_link)).await;
    let web = cookie_of(&answer, WEB).unwrap();
    let first = cookie_of(&answer, KNOWN).unwrap();
    // One that signs the app in is known as well.
    let answer = community.for_app("sign-in", "Ada", SECRET).await;
    let second = cookie_of(&answer, KNOWN).unwrap();

    let body = json!({ "current": SECRET, "new": OTHER });
    let changed = community.post(PAGES[3], &web, body).await;
    assert_eq!(cookie_of(&changed, WEB), None);
    let third = cookie_of(&changed, KNOWN).unwrap();
    let made = community
        .app
        .store()
        .run(|database| database.make_any_reset("ada", unix_time()));
    let code = made.await.unwrap().code;

    let none = Rate {
        burst: 1.0,
        per_second: 0.0001,
    };
    community.limit_guesses(none, none);
    assert_eq!(community.guess("1.1.1.1", "Ada", SECRET).await, 403);
    for old in [&first, &second] {
        let answer = community.log_in_known(old, "Ada", OTHER).await;
        answer.is_error(429, "rate_limited");
    }
    let answer = community.log_in_known(&third, "Ada", OTHER).await;
    assert_eq!(answer.status, StatusCode::OK);
    let fourth = cookie_of(&answer, KNOWN).unwrap();

    let answer = community.use_reset(&code, SECRET).await;
    assert_eq!(answer.status, StatusCode::OK);
    let fifth = cookie_of(&answer, KNOWN).unwrap();
    let answer = community.log_in_known(&fourth, "Ada", SECRET).await;
    answer.is_error(429, "rate_limited");
    let answer = community.log_in_known(&fifth, "Ada", SECRET).await;
    assert_eq!(answer.status, StatusCode::OK);
}

/// A link made for a member would otherwise give away an owner's account.
#[tokio::test]
async fn a_link_ends_when_its_member_becomes_an_owner_or_its_owner_a_member() {
    let community = Community::private().await;
    let ada = community.joined("Ada", &community.owner_link).await;
    let ada = community.id_of(&ada).await;
    let owner = community.token_for("Ada").await;
    let link = community.new_link(&owner, 5).await;
    let id = async |name: &str| community.id_of(&community.joined(name, &link).await).await;
    let (bob, cyd) = (id("Bob").await, id("Cyd").await);
    let role = async |by: &str, id: &str, role: &str| {
        let path = format!("/v1/accounts/{id}/role");
        let body = Some(json!({ "role": role }));
        let answer = community.api("PUT", &path, by, body).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.text);
    };
    let for_bob = community.reset_code(&owner, &bob).await;
    role(&owner, &bob, "owner").await;
    let refused = community.use_reset(&for_bob, OTHER).await;
    refused.is_error(403, "reset_invalid");

    let bobs = community.token_for("Bob").await;
    let from_ada = community.reset_code(&owner, &cyd).await;
    role(&owner, &ada, "member").await;
    let refused = community.use_reset(&from_ada, OTHER).await;
    refused.is_error(403, "reset_invalid");
    // One by somebody who is still an owner works.
    let from_bob = community.reset_code(&bobs, &cyd).await;
    let answer = community.use_reset(&from_bob, OTHER).await;
    assert_eq!(answer.status, StatusCode::OK);
}
