use std::sync::atomic::{AtomicU32, Ordering};

use axum::body::{Body, to_bytes};
use tower::ServiceExt;

use super::*;
use crate::{
    fake_discord::{CLIENT_ID, CLIENT_SECRET, FakeDiscord, fields},
    folder::Folder,
    github::Repository,
    pending::{FIRST_USE, PATIENCE},
    store::DAY,
};

const PUBLIC_URL: &str = "https://starmap.example.org";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const STATE: &str = "app-state-app-state-app-state-app-state-app";
const PORT: u16 = 4173;

struct Community {
    app: Arc<App>,
    discord: FakeDiscord,
    owner_link: String,
    folder: Folder,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("not JSON: {}", self.text))
    }

    fn header(&self, name: &str) -> &str {
        self.headers[name].to_str().unwrap()
    }

    /// Check that this is the error `code`, in the agreed form.
    #[track_caller]
    fn is_error(&self, status: u16, code: &str) {
        let body = self.json();
        assert_eq!(
            (self.status.as_u16(), body["error"].as_str()),
            (status, Some(code))
        );
        assert!(body["message"].as_str().unwrap().ends_with('.'));
        assert_eq!(body.as_object().unwrap().len(), 2);
    }

    /// Check that this is a page for the browser, and goes nowhere.
    #[track_caller]
    fn is_page(&self, status: u16) {
        assert_eq!(self.status.as_u16(), status, "{}", self.text);
        assert!(self.header("content-type").starts_with("text/html"));
        assert!(!self.headers.contains_key("location"));
    }
}

fn user(number: u32) -> Value {
    json!({ "id": format!("9000{number}"), "username": format!("player{number}"), "global_name": null })
}

impl Community {
    async fn new() -> Self {
        Self::with("Test <Org> & \"Friends\"", "on").await
    }

    /// Without private accounts, as before there were any. Those have tests of
    /// their own, also for signing in with Discord next to them.
    async fn with(name: &str, portal: &str) -> Self {
        Self::set_up(name, portal, "off").await
    }

    async fn set_up(name: &str, portal: &str, private: &str) -> Self {
        Self::set_up_with(name, portal, private, None).await
    }

    async fn set_up_with(
        name: &str,
        portal: &str,
        private: &str,
        feedback: Option<Repository>,
    ) -> Self {
        let discord = FakeDiscord::start().await;
        let folder = Folder::new();
        let config = |setting: &str| {
            let value = match setting {
                "PUBLIC_URL" => PUBLIC_URL,
                "DISCORD_CLIENT_ID" => CLIENT_ID,
                "DISCORD_CLIENT_SECRET" => CLIENT_SECRET,
                "SERVER_NAME" => name,
                "WEB_PORTAL" => portal,
                "PASSWORD_SIGN_IN" => private,
                _ => return None,
            };
            Some(value.to_owned())
        };
        let mut config = Config::read(&config).unwrap_or_else(|problem| panic!("{problem}"));
        config.discord = config.discord.replaced_by(&discord.url).unwrap();
        config.feedback = feedback;
        let mut database = Database::open(&folder.0, unix_time()).unwrap();
        let invite = database.owner_invite(unix_time()).unwrap();
        Self {
            owner_link: invite_link(PUBLIC_URL, &invite),
            app: Arc::new(App::new(config, database)),
            discord,
            folder,
        }
    }

    /// Send a request as the reverse proxy, for the client `from`.
    async fn send_from(
        &self,
        from: &str,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Answer {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("x-forwarded-for", from);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let router = router(self.app.clone()).layer(Extension(Peer([127, 0, 0, 1].into())));
        let response = router.oneshot(request.body(body).unwrap()).await.unwrap();
        let answer = Answer {
            status: response.status(),
            headers: response.headers().clone(),
            // Fonts aren't text, but no test looks into them.
            text: String::from_utf8_lossy(
                &to_bytes(response.into_body(), usize::MAX).await.unwrap(),
            )
            .into_owned(),
        };
        // True of every single answer in these tests.
        let is_file = answer.headers.contains_key("etag");
        assert_eq!(answer.header("cache-control") == "no-store", !is_file);
        assert_eq!(answer.header("x-content-type-options"), "nosniff");
        assert_eq!(answer.header("referrer-policy"), "no-referrer");
        let policy = answer.header("content-security-policy");
        let start = if is_file || answer.headers.contains_key("permissions-policy") {
            "default-src 'none'; script-src 'self'; "
        } else {
            "default-src 'none'; style-src 'sha256-"
        };
        assert!(policy.starts_with(start) && policy.contains("frame-ancestors 'none'"));
        assert!(!answer.headers.contains_key("access-control-allow-origin"));
        answer
    }

    /// Send a request from an address that wasn't used before.
    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Answer {
        static CLIENT: AtomicU32 = AtomicU32::new(0x0100_0000);
        let client = std::net::Ipv4Addr::from(CLIENT.fetch_add(1, Ordering::Relaxed));
        self.send_from(&client.to_string(), method, path, headers, body)
            .await
    }

    /// Send a request as the app does.
    async fn api(&self, method: &str, path: &str, token: &str, body: Option<Value>) -> Answer {
        let bearer = format!("Bearer {token}");
        let headers = [("x-star-map-api", "1"), ("authorization", &bearer)];
        self.send(method, path, &headers, body).await
    }

    /// Open the sign-in address. Returns Discord's address and our cookie.
    async fn open(&self) -> (String, String) {
        let challenge = secrets::challenge(VERIFIER);
        let path = format!("/v1/sign-in?port={PORT}&state={STATE}&challenge={challenge}");
        let answer = self.send("GET", &path, &[], None).await;
        if self.app.config.private {
            return self.choose_discord(&answer).await;
        }
        assert_eq!(answer.status, StatusCode::SEE_OTHER);
        let (cookie, attributes) = answer.header("set-cookie").split_once("; ").unwrap();
        assert!(cookie.starts_with("__Host-"));
        assert_eq!(
            attributes,
            "Path=/; Max-Age=600; HttpOnly; Secure; SameSite=Lax"
        );
        (answer.header("location").to_owned(), cookie.to_owned())
    }

    /// Press the button for Discord on the page the app opened.
    async fn choose_discord(&self, page: &Answer) -> (String, String) {
        page.is_page(200);
        let app = json!({
            "port": PORT, "state": STATE, "challenge": secrets::challenge(VERIFIER),
        });
        let headers = [("x-star-map-api", "1"), ("origin", PUBLIC_URL)];
        let body = Some(json!({ "app": app }));
        let answer = self.send("POST", "/v1/web/sign-in", &headers, body).await;
        let cookie = answer.header("set-cookie").split(';').next().unwrap();
        let url = answer.json()["url"].as_str().unwrap().to_owned();
        (url, cookie.to_owned())
    }

    async fn come_back(&self, address: &str, cookie: &str) -> Answer {
        let path = address.strip_prefix(PUBLIC_URL).unwrap();
        self.send("GET", path, &[("cookie", cookie)], None).await
    }

    /// Go through Discord. Returns the one-time code for the app.
    async fn identify(&self, user: Value) -> String {
        let (discord, cookie) = self.open().await;
        let answer = self
            .come_back(&self.discord.agree(&discord, user), &cookie)
            .await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER, "{}", answer.text);
        let location = answer.header("location");
        let start = format!("http://127.0.0.1:{PORT}/signed-in?code=");
        assert!(location.starts_with(&start), "{location}");
        let fields = fields(location);
        assert_eq!(fields["state"], STATE);
        assert_eq!(fields["iss"], PUBLIC_URL);
        assert_eq!(fields.len(), 3);
        assert!(secrets::is_well_formed(&fields["code"]));
        fields["code"].clone()
    }

    async fn finish(&self, code: &str, invite: Option<&str>) -> Answer {
        let body = json!({
            "code": code, "verifier": VERIFIER, "invite": invite, "device": "Linux PC",
        });
        self.api("POST", "/v1/session", "", Some(body)).await
    }

    /// Returns the token and the account's ID.
    async fn sign_in(&self, user: Value, invite: Option<&str>) -> (String, String) {
        let code = self.identify(user).await;
        let answer = self.finish(&code, invite).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        let body = answer.json();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        (text(&body["token"]), text(&body["account"]["id"]))
    }

    async fn owner(&self) -> (String, String) {
        self.sign_in(user(0), Some(&self.owner_link)).await
    }

    async fn new_link(&self, owner: &str, uses: u32) -> String {
        let body = json!({ "uses": uses, "days": 7 });
        let answer = self.api("POST", "/v1/invites", owner, Some(body)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        answer.json()["link"].as_str().unwrap().to_owned()
    }

    fn skip(&self, time: u64) {
        self.app.skipped.fetch_add(time, Ordering::Relaxed);
    }
}

#[tokio::test]
async fn the_first_owner_signs_in() {
    let community = Community::new().await;
    let code = community.identify(user(0)).await;
    let answer = community.finish(&code, Some(&community.owner_link)).await;
    assert_eq!(answer.status, StatusCode::OK);
    let body = answer.json();
    assert_eq!(body.as_object().unwrap().len(), 2);
    assert!(secrets::is_well_formed(body["token"].as_str().unwrap()));
    let account = &body["account"];
    assert_eq!(account["name"], "player0");
    assert_eq!(account["role"], "owner");
    assert_eq!(account["rank"], Value::Null);
    assert_eq!(account["permissions"].as_array().unwrap().len(), 6);
    assert_eq!(account.as_object().unwrap().len(), 5);
    assert!(!answer.text.contains("90000"), "shows the Discord ID");
    assert_eq!(community.discord.access(), (0, 1));

    let me = community
        .api("GET", "/v1/me", body["token"].as_str().unwrap(), None)
        .await;
    let mut expected = account.clone();
    expected["sign_in"] = json!("discord");
    assert_eq!(me.json(), expected);

    // Used once, both the code and the invite are worth nothing.
    community
        .finish(&code, None)
        .await
        .is_error(400, "code_invalid");
    let other = community.identify(user(1)).await;
    let answer = community.finish(&other, Some(&community.owner_link)).await;
    answer.is_error(403, "invite_invalid");
}

#[tokio::test]
async fn only_the_browser_that_started_can_come_back() {
    let community = Community::new().await;
    let (discord, cookie) = community.open().await;
    let (_, other_cookie) = community.open().await;
    let back = community.discord.agree(&discord, user(0));

    for wrong in ["", "a=b", &other_cookie, &cookie[..cookie.len() - 1]] {
        community.come_back(&back, wrong).await.is_page(400);
    }
    let other_state = back.replace(&fields(&discord)["state"], STATE);
    community
        .come_back(&other_state, &cookie)
        .await
        .is_page(400);
    for query in [
        "",
        "?",
        "?code=x",
        "?state=x&state=y",
        "?error=access_denied",
    ] {
        let address = format!("{PUBLIC_URL}/v1/discord/callback{query}");
        community.come_back(&address, &cookie).await.is_page(400);
    }
    // Discord was never asked, and none of that spoiled the real sign-in.
    assert_eq!(community.discord.access(), (0, 0));
    let cookies = format!("a=b; {cookie}; c=d");
    let answer = community.come_back(&back, &cookies).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    assert!(
        answer
            .header("set-cookie")
            .contains("=; Path=/; Max-Age=0;")
    );

    community.come_back(&back, &cookie).await.is_page(400);
}

#[tokio::test]
async fn a_stolen_code_is_worthless_without_the_verifier() {
    let community = Community::new().await;
    for verifier in [STATE, "", &secrets::challenge(VERIFIER)] {
        let code = community.identify(user(0)).await;
        let link = &community.owner_link;
        let body = json!({ "code": code, "verifier": verifier, "invite": link, "device": "" });
        let answer = community.api("POST", "/v1/session", "", Some(body)).await;
        answer.is_error(400, "code_invalid");
        // A thief gets one guess, and the player starts again.
        let answer = community.finish(&code, Some(link)).await;
        answer.is_error(400, "code_invalid");
    }
    let answer = community.finish(STATE, None).await;
    answer.is_error(400, "code_invalid");
}

#[tokio::test]
async fn sign_ins_run_out_after_ten_minutes() {
    let community = Community::new().await;
    let link = Some(community.owner_link.as_str());
    let (discord, cookie) = community.open().await;
    let back = community.discord.agree(&discord, user(0));
    community.skip(PATIENCE);
    community.come_back(&back, &cookie).await.is_page(400);

    // A code that the app didn't pick up at once is worth nothing.
    let code = community.identify(user(0)).await;
    community.skip(FIRST_USE);
    let answer = community.finish(&code, link).await;
    answer.is_error(400, "code_invalid");

    // One that only lacks an invite lasts ten minutes, however often it's tried.
    let code = community.identify(user(0)).await;
    community.skip(FIRST_USE / 2);
    let answer = community.finish(&code, None).await;
    answer.is_error(403, "invite_required");
    community.skip(PATIENCE - FIRST_USE);
    let answer = community.finish(&code, Some("000000000000")).await;
    answer.is_error(403, "invite_invalid");
    community.skip(FIRST_USE / 2);
    let answer = community.finish(&code, link).await;
    answer.is_error(400, "code_invalid");
}

#[tokio::test]
async fn a_newcomer_may_try_again_with_a_working_invite() {
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let link = community.new_link(&owner, 1).await;
    let used_up = community.new_link(&owner, 1).await;
    community.sign_in(user(1), Some(&used_up)).await;

    let code = community.identify(user(2)).await;
    for none in [None, Some(""), Some(" ")] {
        let answer = community.finish(&code, none).await;
        answer.is_error(403, "invite_required");
    }
    let long = "0".repeat(5000);
    for wrong in [
        "000000000000",
        "' OR 1=1 --",
        &link[..link.len() - 1],
        &used_up,
        &long,
    ] {
        let answer = community.finish(&code, Some(wrong)).await;
        answer.is_error(403, "invite_invalid");
    }
    // As typed by hand from a picture of the link.
    let typed = link.rsplit('/').next().unwrap().to_lowercase();
    let typed = format!(" {}-{} ", &typed[..4], &typed[4..]);
    let answer = community.finish(&code, Some(&typed)).await;
    assert_eq!(answer.json()["account"]["role"], "member");

    // From now on no invite is needed, and a wrong one doesn't matter.
    community.sign_in(user(2), None).await;
    community.sign_in(user(2), Some("000000000000")).await;

    let expired = community.new_link(&owner, 1).await;
    community.skip(7 * DAY);
    let code = community.identify(user(3)).await;
    let answer = community.finish(&code, Some(&expired)).await;
    answer.is_error(403, "invite_invalid");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_invite_for_one_lets_only_one_in() {
    let community = Arc::new(Community::new().await);
    let (owner, _) = community.owner().await;
    for round in 0..5 {
        let link = community.new_link(&owner, 1).await;
        let mut racing = Vec::new();
        for racer in 0..4 {
            let code = community.identify(user(100 + round * 10 + racer)).await;
            let (community, link) = (community.clone(), link.clone());
            racing.push(tokio::spawn(async move {
                community.finish(&code, Some(&link)).await
            }));
        }
        let mut joined = 0;
        for racer in racing {
            let answer = racer.await.unwrap();
            if answer.status == StatusCode::OK {
                joined += 1;
            } else {
                answer.is_error(403, "invite_invalid");
            }
        }
        assert_eq!(joined, 1);
    }
    let accounts = community.api("GET", "/v1/accounts", &owner, None).await;
    assert_eq!(accounts.json()["accounts"].as_array().unwrap().len(), 6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_signs_in_only_one_of_two_at_once() {
    let community = Arc::new(Community::new().await);
    community.owner().await;
    for _ in 0..5 {
        let code = community.identify(user(0)).await;
        let racing: Vec<_> = (0..4)
            .map(|_| {
                let (community, code) = (community.clone(), code.clone());
                tokio::spawn(async move { community.finish(&code, None).await })
            })
            .collect();
        let mut signed_in = 0;
        for racer in racing {
            let answer = racer.await.unwrap();
            if answer.status == StatusCode::OK {
                signed_in += 1;
            } else {
                answer.is_error(400, "code_invalid");
            }
        }
        assert_eq!(signed_in, 1);
    }
}

#[tokio::test]
async fn a_removed_player_is_out_and_stays_out() {
    let community = Community::new().await;
    let (owner, owner_id) = community.owner().await;
    let link = community.new_link(&owner, 5).await;
    let (member, member_id) = community.sign_in(user(1), Some(&link)).await;
    let (other, _) = community.sign_in(user(2), Some(&link)).await;
    let waiting = community.identify(user(1)).await;

    let path = format!("/v1/accounts/{member_id}");
    let answer = community.api("DELETE", &path, &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let again = community.api("DELETE", &path, &owner, None).await;
    again.is_error(404, "not_found");
    let own = format!("/v1/accounts/{owner_id}");
    let answer = community.api("DELETE", &own, &owner, None).await;
    answer.is_error(403, "not_allowed");

    let me = community.api("GET", "/v1/me", &member, None).await;
    me.is_error(401, "signed_out");
    let answer = community.finish(&waiting, Some(&link)).await;
    answer.is_error(403, "blocked");
    let code = community.identify(user(1)).await;
    community.finish(&code, None).await.is_error(403, "blocked");
    let me = community.api("GET", "/v1/me", &other, None).await;
    assert_eq!(me.status, StatusCode::OK);

    // Only an owner's invite from the server itself lifts that.
    let now = community.app.now();
    let invite = community
        .app
        .store()
        .run(move |database| database.owner_invite(now))
        .await
        .unwrap();
    let (back, _) = community.sign_in(user(1), Some(&invite.code)).await;
    let me = community.api("GET", "/v1/me", &back, None).await;
    assert_eq!(me.json()["role"], "owner");
}

#[tokio::test]
async fn an_owner_can_let_a_removed_player_back_in() {
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let link = community.new_link(&owner, 5).await;
    let (_, member_id) = community.sign_in(user(1), Some(&link)).await;
    let none = community.api("GET", "/v1/blocked", &owner, None).await;
    assert_eq!(none.json(), json!({ "blocked": [] }));

    let path = format!("/v1/accounts/{member_id}");
    let answer = community.api("DELETE", &path, &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let list = community.api("GET", "/v1/blocked", &owner, None).await;
    assert!(!list.text.contains("90001"), "shows the Discord ID");
    let blocked = list.json()["blocked"].clone();
    assert_eq!(blocked.as_array().unwrap().len(), 1);
    assert_eq!(blocked[0].as_object().unwrap().len(), 4);
    assert_eq!(blocked[0]["can"], json!(["let_back_in"]));
    assert_eq!(blocked[0]["name"], "player1");
    assert_eq!(blocked[0]["blocked_at"].as_u64().unwrap() % DAY, 0);

    let unknown = community
        .api("DELETE", "/v1/blocked/nobody", &owner, None)
        .await;
    unknown.is_error(404, "not_found");
    let path = format!("/v1/blocked/{}", blocked[0]["id"].as_str().unwrap());
    let answer = community.api("DELETE", &path, &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let again = community.api("DELETE", &path, &owner, None).await;
    again.is_error(404, "not_found");
    let none = community.api("GET", "/v1/blocked", &owner, None).await;
    assert_eq!(none.json(), json!({ "blocked": [] }));

    // Letting them back in is no invite. With one they are a plain member.
    let code = community.identify(user(1)).await;
    let answer = community.finish(&code, None).await;
    answer.is_error(403, "invite_required");
    let answer = community.finish(&code, Some(&link)).await;
    assert_eq!(answer.json()["account"]["role"], "member");
}

#[tokio::test]
async fn members_and_strangers_cannot_do_what_owners_can() {
    let community = Community::new().await;
    let (owner, owner_id) = community.owner().await;
    let link = community.new_link(&owner, 5).await;
    let (member, _) = community.sign_in(user(1), Some(&link)).await;
    let invites = community.api("GET", "/v1/invites", &owner, None).await;
    let invite_id = invites.json()["invites"][0]["id"].clone();
    let invite = format!("/v1/invites/{}", invite_id.as_str().unwrap());
    let account = format!("/v1/accounts/{owner_id}");
    let (rank, role) = (format!("{account}/rank"), format!("{account}/role"));
    let new_rank = json!({ "name": "Mine", "permissions": ["invite"] });

    for (method, path, body) in [
        ("GET", "/v1/invites", None),
        ("POST", "/v1/invites", Some(json!({ "uses": 1, "days": 1 }))),
        ("POST", "/v1/invites", Some(json!("nonsense"))),
        ("DELETE", &invite, None),
        ("DELETE", &account, None),
        ("PUT", &rank, Some(json!({ "rank": "member" }))),
        ("PUT", &role, Some(json!({ "role": "member" }))),
        ("PUT", &role, Some(json!("nonsense"))),
        ("POST", "/v1/ranks", Some(new_rank.clone())),
        ("PUT", "/v1/ranks", Some(json!({ "order": ["officer"] }))),
        ("PUT", "/v1/ranks/member", Some(new_rank)),
        ("DELETE", "/v1/ranks/officer", None),
        ("GET", "/v1/log", None),
        ("DELETE", "/v1/accounts/nobody", None),
        ("GET", "/v1/blocked", None),
        ("DELETE", "/v1/blocked/nobody", None),
    ] {
        let answer = community.api(method, path, &member, body.clone()).await;
        answer.is_error(403, "not_allowed");
        for token in ["", STATE, "short", &link] {
            let answer = community.api(method, path, token, body.clone()).await;
            answer.is_error(401, "signed_out");
        }
    }
    for (method, path) in [
        ("GET", "/v1/me"),
        ("GET", "/v1/accounts"),
        ("GET", "/v1/ranks"),
        ("DELETE", "/v1/me"),
        ("DELETE", "/v1/session"),
        ("DELETE", "/v1/sessions"),
    ] {
        let answer = community.api(method, path, STATE, None).await;
        answer.is_error(401, "signed_out");
        let headers = [("x-star-map-api", "1")];
        let answer = community.send(method, path, &headers, None).await;
        answer.is_error(401, "signed_out");
    }
    let after = community.api("GET", "/v1/invites", &owner, None).await;
    assert_eq!(after.json(), invites.json());
}

#[tokio::test]
async fn the_app_must_speak_a_known_version() {
    let community = Community::new().await;
    let me = async |version: &str| {
        let headers = [("x-star-map-api", version)];
        community.send("GET", "/v1/me", &headers, None).await
    };
    me("0").await.is_error(426, "update_required");
    me("2").await.is_error(400, "server_outdated");
    me("1").await.is_error(401, "signed_out");
    for wrong in ["", "one", "-1", "99999999999"] {
        me(wrong).await.is_error(400, "bad_request");
    }
    let answer = community.send("POST", "/v1/session", &[], None).await;
    answer.is_error(400, "bad_request");

    let status = community.send("GET", "/v1/status", &[], None).await;
    let expected = json!({
        "name": "Test <Org> & \"Friends\"",
        "version": env!("CARGO_PKG_VERSION"),
        "api": { "min": 1, "max": 1 },
        "portal": true,
        "feedback": false,
    });
    assert_eq!(status.json(), expected);
    let health = community.send("GET", "/healthz", &[], None).await;
    assert_eq!((health.status.as_u16(), health.text.as_str()), (200, "ok"));
}

#[tokio::test]
async fn a_failure_at_discord_is_told_to_the_app() {
    let community = Community::new().await;
    let outcome = async |query: &str| {
        let (discord, cookie) = community.open().await;
        let state = &fields(&discord)["state"];
        let address = format!("{PUBLIC_URL}/v1/discord/callback?{query}&state={state}");
        let answer = community.come_back(&address, &cookie).await;
        answer.header("location").to_owned()
    };
    let issuer = "&iss=https%3A%2F%2Fstarmap.example.org";
    let expected =
        |error| format!("http://127.0.0.1:{PORT}/signed-in?error={error}&state={STATE}{issuer}");
    assert_eq!(outcome("error=access_denied").await, expected("cancelled"));
    for failure in [
        "error=server_error",
        "error=http://evil.example",
        "a=b",
        "code=invented",
        "code=x&error=y",
    ] {
        assert_eq!(outcome(failure).await, expected("failed"), "{failure}");
    }

    for (path, revoked) in [("token", 0), ("user", 1)] {
        community.discord.break_down(Some(path));
        let (discord, cookie) = community.open().await;
        let back = community.discord.agree(&discord, user(0));
        let answer = community.come_back(&back, &cookie).await;
        assert_eq!(answer.header("location"), expected("failed"));
        // The access is given back even though it was of no use.
        assert_eq!(community.discord.access(), (0, revoked));
    }
    community.discord.break_down(None);
    let (discord, cookie) = community.open().await;
    let strange = json!({ "id": "1; DROP TABLE accounts", "username": "a", "global_name": null });
    let back = community.discord.agree(&discord, strange);
    let answer = community.come_back(&back, &cookie).await;
    assert_eq!(answer.header("location"), expected("failed"));
}

#[tokio::test]
async fn names_are_cleaned_and_kept_up_to_date() {
    let community = Community::new().await;
    let named = |name: Value| json!({ "id": "90000", "username": "plain", "global_name": name });
    let mut link = Some(community.owner_link.as_str());
    for (name, shown) in [
        (json!("Ada\u{202e}\n <b>"), "Ada <b>".to_owned()),
        (json!("x".repeat(100)), "x".repeat(32)),
        (json!("\u{200b}\u{202e}"), "plain".into()),
        (Value::Null, "plain".into()),
    ] {
        let (token, _) = community.sign_in(named(name), link.take()).await;
        let me = community.api("GET", "/v1/me", &token, None).await;
        assert_eq!(me.json()["name"], shown);
    }
}

#[tokio::test]
async fn the_only_owner_stays_as_long_as_there_are_members() {
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let link = community.new_link(&owner, 5).await;
    let (member, _) = community.sign_in(user(1), Some(&link)).await;
    let answer = community.api("DELETE", "/v1/me", &owner, None).await;
    answer.is_error(403, "not_allowed");

    let answer = community.api("DELETE", "/v1/me", &member, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let me = community.api("GET", "/v1/me", &member, None).await;
    me.is_error(401, "signed_out");
    // Unlike a removed player, they may come back with an invite.
    let code = community.identify(user(1)).await;
    let answer = community.finish(&code, None).await;
    answer.is_error(403, "invite_required");
    let answer = community.finish(&code, Some(&link)).await;
    let member = answer.json()["token"].as_str().unwrap().to_owned();
    community.api("DELETE", "/v1/me", &member, None).await;

    let answer = community.api("DELETE", "/v1/me", &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let me = community.api("GET", "/v1/me", &owner, None).await;
    me.is_error(401, "signed_out");
    // The owner's invites went with them, so nobody joins without an owner.
    let code = community.identify(user(2)).await;
    let answer = community.finish(&code, Some(&link)).await;
    answer.is_error(403, "invite_invalid");
}

#[tokio::test]
async fn owners_manage_invites() {
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let now = community.app.now();
    let body = json!({ "uses": 2, "days": 3 });
    let answer = community
        .api("POST", "/v1/invites", &owner, Some(body))
        .await;
    let invite = answer.json();
    assert_eq!(invite["by"], "player0");
    assert_eq!(invite.as_object().unwrap().len(), 5);
    assert_eq!(invite["uses_left"], 2);
    let expires_at = invite["expires_at"].as_u64().unwrap();
    assert!((now + 3 * DAY..now + 3 * DAY + 60_000).contains(&expires_at));
    let link = invite["link"].as_str().unwrap();
    let code = link.strip_prefix(&format!("{PUBLIC_URL}/invite/")).unwrap();
    assert_eq!(code.len(), 12);

    for (uses, days) in [(0, 1), (51, 1), (1, 0), (1, 31), (-1, 1)] {
        let body = Some(json!({ "uses": uses, "days": days }));
        let answer = community.api("POST", "/v1/invites", &owner, body).await;
        answer.is_error(400, "bad_request");
    }
    // An invite for an owner isn't shown among those to hand out.
    let hidden = community
        .app
        .store()
        .run(move |database| database.owner_invite(now))
        .await
        .unwrap();
    community.sign_in(user(1), Some(link)).await;
    let list = community.api("GET", "/v1/invites", &owner, None).await;
    let mut expected = invite.clone();
    expected["uses_left"] = json!(1);
    assert_eq!(list.json(), json!({ "invites": [expected] }));

    let path = format!("/v1/invites/{}", hidden.id);
    let answer = community.api("DELETE", &path, &owner, None).await;
    answer.is_error(404, "not_found");
    let path = format!("/v1/invites/{}", invite["id"].as_str().unwrap());
    let answer = community.api("DELETE", &path, &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let code = community.identify(user(2)).await;
    let answer = community.finish(&code, Some(link)).await;
    answer.is_error(403, "invite_invalid");
}

#[tokio::test]
async fn signing_out_ends_one_session_or_all() {
    let community = Community::new().await;
    let (first, _) = community.owner().await;
    let (second, _) = community.sign_in(user(0), None).await;
    let (third, _) = community.sign_in(user(0), None).await;
    let signed_in = async |token: &str| {
        let answer = community.api("GET", "/v1/me", token, None).await;
        answer.status == StatusCode::OK
    };
    let answer = community.api("DELETE", "/v1/session", &first, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert!(!signed_in(&first).await && signed_in(&second).await && signed_in(&third).await);
    let answer = community.api("DELETE", "/v1/sessions", &second, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert!(!signed_in(&second).await && !signed_in(&third).await);

    // Only so many devices, or a player could fill the disk with sessions.
    let (oldest, _) = community.sign_in(user(0), None).await;
    community.skip(DAY);
    for _ in 0..19 {
        community.sign_in(user(0), None).await;
    }
    assert!(signed_in(&oldest).await);
    let mut tokens = Vec::new();
    community.skip(DAY);
    for _ in 0..20 {
        tokens.push(community.sign_in(user(0), None).await.0);
    }
    assert!(!signed_in(&oldest).await);
    for token in tokens {
        assert!(signed_in(&token).await);
    }
}

#[tokio::test]
async fn sessions_end_after_ninety_unused_days() {
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let last_seen = async |token: &str| {
        let answer = community.api("GET", "/v1/accounts", token, None).await;
        let account = answer.json()["accounts"][0].clone();
        assert_eq!(account.as_object().unwrap().len(), 7);
        assert!(account["joined_at"].as_u64().unwrap() <= community.app.now());
        account["last_seen_at"].as_u64().unwrap()
    };
    for _ in 0..3 {
        // Using it, for whatever, starts the ninety days again.
        community.skip(90 * DAY);
        let now = community.app.now();
        // Today isn't told before it is over, so this is the time before.
        assert_eq!(last_seen(&owner).await, now - now % DAY - 90 * DAY);
    }
    community.skip(91 * DAY);
    let me = community.api("GET", "/v1/me", &owner, None).await;
    me.is_error(401, "signed_out");
}

impl Community {
    /// Requests that are used up don't come back while a slow machine is still
    /// sending more of them.
    fn nothing_comes_back(&mut self) {
        let slow = |rate: Rate| Rate {
            per_second: 0.001,
            ..rate
        };
        let app = Arc::get_mut(&mut self.app).unwrap();
        app.other_limit = Limiter::new(slow(OTHER_CLIENT), slow(OTHER_NETWORK));
        app.here_limit = Limiter::new(slow(HERE_CLIENT), slow(HERE_NETWORK));
        app.status_limit = Limiter::new(slow(HERE_CLIENT), slow(HERE_NETWORK));
        app.vitals_limit = Limiter::new(slow(VITALS_CLIENT), slow(VITALS_NETWORK));
    }
}

#[tokio::test]
async fn too_many_requests_are_refused_by_client() {
    let mut community = Community::new().await;
    community.nothing_comes_back();
    let path = format!(
        "/v1/sign-in?port={PORT}&state={STATE}&challenge={}",
        secrets::challenge(VERIFIER)
    );
    for number in 0..20 {
        // What the client writes there itself doesn't make it someone else.
        let from = format!("8.8.8.{number}, 7.7.7.7");
        let answer = community.send_from(&from, "GET", &path, &[], None).await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER);
    }
    let answer = community
        .send_from("7.7.7.7", "GET", &path, &[], None)
        .await;
    answer.is_page(429);
    let api = [("x-star-map-api", "1")];
    let body = Some(json!({}));
    let answer = community
        .send_from("7.7.7.7", "POST", "/v1/session", &api, body)
        .await;
    answer.is_error(429, "rate_limited");
    let wait: u64 = answer.header("retry-after").parse().unwrap();
    assert!((1..=3).contains(&wait));
    // Everything else has its own limit, also for guessing at tokens.
    for _ in 0..OTHER_CLIENT.burst as u32 {
        let answer = community
            .send_from("7.7.7.7", "GET", "/v1/me", &api, None)
            .await;
        answer.is_error(401, "signed_out");
    }
    let answer = community
        .send_from("7.7.7.7", "GET", "/v1/me", &api, None)
        .await;
    answer.is_error(429, "rate_limited");
    let answer = community
        .send_from("7.7.7.7", "GET", "/nothing", &[], None)
        .await;
    answer.is_error(429, "rate_limited");

    let answer = community.send("GET", &path, &[], None).await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);

    // Docker's check comes from the container itself, and only that is exempt.
    for (from, count, refused) in [
        ("7.7.7.7", 3, true),
        ("", OTHER_CLIENT.burst as u32 + 10, false),
    ] {
        for _ in 0..count {
            let answer = community.send_from(from, "GET", "/healthz", &[], None);
            assert_eq!(
                answer.await.status == StatusCode::TOO_MANY_REQUESTS,
                refused
            );
        }
    }
}

#[tokio::test]
async fn a_few_networks_cannot_keep_everyone_from_signing_in() {
    let community = Community::new().await;
    let challenge = secrets::challenge(VERIFIER);
    let path = format!("/v1/sign-in?port={PORT}&state={STATE}&challenge={challenge}");
    let mut allowed = 0;
    for request in 0..1000 {
        let from = format!("2001:db8:0:{:x}::1", request / 20);
        let answer = community.send_from(&from, "GET", &path, &[], None).await;
        allowed += u32::from(answer.status == StatusCode::SEE_OTHER);
    }
    assert!((40..60).contains(&allowed), "{allowed}");
    community.owner().await;
    let answer = community
        .send_from("2001:db8:1::1", "GET", &path, &[], None)
        .await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn only_what_reaches_discord_counts_for_everyone() {
    let mut community = Community::new().await;
    Arc::get_mut(&mut community.app).unwrap().discord_limit = Shared::new(Rate {
        burst: 1.0,
        per_second: 0.001,
    });
    let (discord, cookie) = community.open().await;
    let back = community.discord.agree(&discord, user(0));
    for _ in 0..10 {
        community.come_back(&back, "a=b").await.is_page(400);
        let state = &fields(&discord)["state"];
        let invented = back.replace(state, STATE);
        community.come_back(&invented, &cookie).await.is_page(400);
    }
    let answer = community.come_back(&back, &cookie).await;
    assert!(answer.header("location").contains("?code="));

    let (discord, cookie) = community.open().await;
    let back = community.discord.agree(&discord, user(0));
    let answer = community.come_back(&back, &cookie).await;
    assert!(answer.header("location").contains("?error=failed&"));
    // Discord wasn't asked a second time.
    assert_eq!(community.discord.access(), (0, 1));
}

/// A body that is announced but never comes.
struct Endless;

impl hyper::body::Body for Endless {
    type Data = hyper::body::Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        std::task::Poll::Pending
    }
}

/// `what` is a method and a path.
async fn send_endless(app: Arc<App>, from: &str, what: &str, token: &str) -> (u16, Value) {
    let (method, path) = what.split_once(' ').unwrap();
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("x-forwarded-for", from)
        .header("x-star-map-api", "1")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(Body::new(Endless))
        .unwrap();
    let router = router(app).layer(Extension(Peer([127, 0, 0, 1].into())));
    let response = router.oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    (status, body["error"].clone())
}

#[tokio::test]
async fn nobody_is_waited_for_long() {
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let link = community.new_link(&owner, 1).await;
    let (member, _) = community.sign_in(user(1), Some(&link)).await;
    // From here on time only passes while all wait for it.
    tokio::time::pause();
    let send = async |what, token: &str| {
        let started = tokio::time::Instant::now();
        let (status, error) = send_endless(community.app.clone(), "1.1.1.1", what, token).await;
        let error = error.as_str().unwrap().to_owned();
        (status, error, started.elapsed().as_secs())
    };
    // Whoever may not do it anyway isn't waited for at all.
    for (token, status, error) in [(STATE, 401, "signed_out"), (&member, 403, "not_allowed")] {
        let answer = send("POST /v1/invites", token).await;
        assert_eq!(answer, (status, error.into(), 0));
    }
    for what in [
        "POST /v1/hauls/a/party",
        "PUT /v1/live/card",
        "PUT /v1/live/vitals",
    ] {
        let answer = send(what, STATE).await;
        assert_eq!(answer, (401, "signed_out".into(), 0), "{what}");
    }
    // Not the code of a request that is wrong: this one can be sent again.
    for (what, token, seconds) in [
        ("POST /v1/invites", &*owner, 5),
        ("POST /v1/session", "", 5),
        ("POST /v1/hauls", &member, 15),
        ("PUT /v1/hauls/a/close", &member, 5),
        ("PUT /v1/hauls/a/parts/b/progress", &member, 5),
        ("DELETE /v1/hauls/a/parts/b/claim", &member, 5),
        ("POST /v1/hauls/a/party", &member, 5),
        ("PUT /v1/live/card", &member, 5),
        ("PUT /v1/live/vitals", &member, 5),
    ] {
        let answer = send(what, token).await;
        assert_eq!(answer, (408, "too_slow".into(), seconds), "{what}");
    }
}

#[tokio::test]
async fn one_client_has_only_so_many_requests_at_once() {
    let community = Community::new().await;
    let status = async |from: &str| {
        let answer = community.send_from(from, "GET", "/v1/status", &[], None);
        answer.await.status.as_u16()
    };
    let mut slow = Vec::new();
    for _ in 0..AT_ONCE_CLIENT {
        assert_eq!(status("2001:db8::1").await, 200);
        let app = community.app.clone();
        slow.push(tokio::spawn(async move {
            send_endless(app, "2001:db8::1", "POST /v1/session", "").await
        }));
        tokio::task::yield_now().await;
    }
    assert_eq!(status("2001:db8::2").await, 429);
    assert_eq!(status("2001:db8:0:1::1").await, 200);
    assert_eq!(status("1.1.1.1").await, 200);
    // Room comes back when a player gives up, not only with an answer.
    let first = slow.pop().unwrap();
    first.abort();
    assert!(first.await.is_err());
    assert_eq!(status("2001:db8::1").await, 200);
    for slow in slow {
        slow.abort();
    }
}

#[tokio::test]
async fn an_owner_link_is_used_up_even_by_an_owner() {
    let community = Community::new().await;
    community.owner().await;
    let now = community.app.now();
    let invite = community
        .app
        .store()
        .run(move |database| database.owner_invite(now))
        .await
        .unwrap();
    community.sign_in(user(0), Some(&invite.code)).await;
    let code = community.identify(user(1)).await;
    let answer = community.finish(&code, Some(&invite.code)).await;
    answer.is_error(403, "invite_invalid");
}

#[tokio::test]
async fn a_player_reaching_the_server_directly_is_not_a_proxy() {
    let community = Community::new().await;
    let router = router(community.app.clone()).layer(Extension(Peer([9, 9, 9, 9].into())));
    let mut refused = 0;
    for number in 0..25 {
        let request = Request::get("/v1/sign-in")
            .header("x-forwarded-for", format!("8.8.8.{number}"))
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        refused += u32::from(response.status() == StatusCode::TOO_MANY_REQUESTS);
    }
    assert!(refused >= 4);
}

#[tokio::test]
async fn sign_in_addresses_are_checked() {
    let community = Community::new().await;
    let challenge = secrets::challenge(VERIFIER);
    for (port, state, challenge) in [
        ("80", STATE, challenge.as_str()),
        ("1023", STATE, &challenge),
        ("65536", STATE, &challenge),
        ("4173@evil.example", STATE, &challenge),
        ("", STATE, &challenge),
        ("4173", "short", &challenge),
        ("4173", &STATE.replace('-', "%26"), &challenge),
        ("4173", STATE, "short"),
    ] {
        let path = format!("/v1/sign-in?port={port}&state={state}&challenge={challenge}");
        community.send("GET", &path, &[], None).await.is_page(400);
    }
    community
        .send("GET", "/v1/sign-in", &[], None)
        .await
        .is_page(400);
}

#[tokio::test]
async fn the_invite_page_without_the_portal_is_the_same_for_every_code() {
    let community = Community::with("Test <Org> & \"Friends\"", "off").await;
    let path = community.owner_link.strip_prefix(PUBLIC_URL).unwrap();
    let page = community.send("GET", path, &[], None).await;
    page.is_page(200);
    assert!(
        page.text
            .contains("Test &lt;Org&gt; &amp; &quot;Friends&quot;")
    );
    assert!(page.text.contains(RELEASES));
    for wrong in ["<script", "{title}", "{body}", "{style}"] {
        assert!(!page.text.contains(wrong), "{wrong}");
    }
    for other in ["/invite/000000000000", "/invite/%3Cscript%3E"] {
        let other = community.send("GET", other, &[], None).await;
        assert_eq!((other.status, other.text), (page.status, page.text.clone()));
    }
}

#[tokio::test]
async fn other_requests_get_a_plain_error() {
    let community = Community::new().await;
    for (method, path) in [
        ("POST", "/"),
        ("GET", "/portal"),
        ("GET", "/v1"),
        ("GET", "/v1/session"),
        ("POST", "/v1/status"),
        ("OPTIONS", "/v1/me"),
    ] {
        let answer = community.send(method, path, &[], None).await;
        answer.is_error(404, "not_found");
    }
    let large = json!({ "code": "x".repeat(BODY_LIMIT) });
    for body in [
        large,
        json!({}),
        json!([]),
        json!({ "code": 1, "verifier": "" }),
    ] {
        let answer = community.api("POST", "/v1/session", "", Some(body)).await;
        answer.is_error(400, "bad_request");
    }
}

#[tokio::test]
async fn a_broken_database_is_admitted_and_the_code_survives_it() {
    let community = Community::new().await;
    let code = community.identify(user(0)).await;
    let path = community.folder.0.join("community.db");
    let other = rusqlite::Connection::open(path).unwrap();
    other
        .execute_batch("ALTER TABLE accounts RENAME TO hidden")
        .unwrap();
    let link = Some(community.owner_link.as_str());
    community
        .finish(&code, link)
        .await
        .is_error(503, "unavailable");
    let health = community.send("GET", "/healthz", &[], None).await;
    health.is_error(503, "unavailable");
    other
        .execute_batch("ALTER TABLE hidden RENAME TO accounts")
        .unwrap();
    // That didn't make it last any longer.
    community.skip(FIRST_USE / 2);
    assert_eq!(community.finish(&code, link).await.status, StatusCode::OK);
}

#[tokio::test]
async fn nothing_secret_is_written_down() {
    let community = Community::new().await;
    let code = community.identify(user(0)).await;
    let answer = community.finish(&code, Some(&community.owner_link)).await;
    let token = answer.json()["token"].as_str().unwrap().to_owned();
    for name in ["community.db", "community.db-wal"] {
        let bytes = std::fs::read(community.folder.0.join(name)).unwrap();
        let contains = |text: &str| {
            bytes
                .windows(text.len())
                .any(|window| window == text.as_bytes())
        };
        assert!(!contains(&token) && !contains(&code) && !contains("discord-access"));
        assert!(!contains(CLIENT_SECRET));
    }
}

#[path = "web_board_tests.rs"]
mod board;
#[path = "web_feedback_tests.rs"]
mod feedback;
#[path = "web_hauls_tests.rs"]
mod hauls;
#[path = "web_live_tests.rs"]
mod live;
#[path = "web_operations_tests.rs"]
mod operations;
#[path = "web_party_tests.rs"]
mod party;
#[path = "web_portal_tests.rs"]
mod portal;
#[path = "web_private_tests.rs"]
mod private;
#[path = "web_rank_tests.rs"]
mod ranks;
