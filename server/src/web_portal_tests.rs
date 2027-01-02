//! The page for browsers: its files, its sign-in, and when its cookie counts.

use super::*;

const WEB: &str = "__Host-star-map-web";
const ATTEMPT: &str = "__Host-star-map-sign-in";
/// What a browser sends along for a script on our own page.
const OWN: [(&str, &str); 3] = [
    ("x-star-map-api", "1"),
    ("origin", PUBLIC_URL),
    ("sec-fetch-site", "same-origin"),
];

impl Answer {
    /// The value and the rest of a cookie this sets.
    fn sets(&self, name: &str) -> Option<(String, String)> {
        let cookies = self.headers.get_all("set-cookie").iter();
        let mut cookies = cookies.filter_map(|cookie| {
            let (cookie, attributes) = cookie.to_str().unwrap().split_once("; ").unwrap();
            let value = cookie.strip_prefix(name)?.strip_prefix('=')?;
            Some((value.to_owned(), attributes.to_owned()))
        });
        let cookie = cookies.next();
        assert!(cookies.next().is_none(), "sets {name} twice");
        cookie
    }

    #[track_caller]
    fn goes_to(&self, address: &str) {
        assert_eq!(self.status, StatusCode::SEE_OTHER, "{}", self.text);
        assert_eq!(self.header("location"), address);
        let (value, attributes) = self.sets(ATTEMPT).unwrap();
        assert!(value.is_empty() && attributes.contains("Max-Age=0;"));
    }
}

impl Community {
    /// Send a request as a script on our page does.
    async fn page(&self, method: &str, path: &str, web: &str, body: Option<Value>) -> Answer {
        let cookie = format!("other=1; {WEB}={web}");
        let headers = [&OWN[..], &[("cookie", &cookie)]].concat();
        self.send(method, path, &headers, body).await
    }

    /// Returns Discord's address and the cookie for coming back.
    async fn open_web(&self, web: &str, invite: Option<&str>) -> (String, String) {
        let body = json!({ "invite": invite });
        let answer = self.page("POST", "/v1/web/sign-in", web, Some(body)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        let (value, attributes) = answer.sets(ATTEMPT).unwrap();
        let expected = "Path=/; Max-Age=600; HttpOnly; Secure; SameSite=Lax";
        assert_eq!(attributes, expected);
        assert!(answer.sets(WEB).is_none());
        let body = answer.json();
        assert_eq!(body.as_object().unwrap().len(), 1);
        let url = body["url"].as_str().unwrap().to_owned();
        (url, format!("{ATTEMPT}={value}"))
    }

    /// Go through a whole sign-in on the web, in a browser that has `web`.
    async fn try_web(&self, user: Value, web: &str, invite: Option<&str>) -> Answer {
        let (discord, cookie) = self.open_web(web, invite).await;
        let back = self.discord.agree(&discord, user);
        self.come_back(&back, &cookie).await
    }

    /// Returns the secret in the cookie.
    async fn web_sign_in(&self, user: Value, web: &str, invite: Option<&str>) -> String {
        let answer = self.try_web(user, web, invite).await;
        let location = answer.header("location");
        assert!(["/", "/?joined=1"].contains(&location), "{location}");
        let (secret, attributes) = answer.sets(WEB).unwrap();
        let expected = "Path=/; Max-Age=604800; HttpOnly; Secure; SameSite=Strict";
        assert_eq!(attributes, expected);
        assert!(secrets::is_well_formed(&secret));
        secret
    }

    async fn is_signed_in(&self, web: &str) -> bool {
        let answer = self.page("GET", "/v1/me", web, None).await;
        if answer.status != StatusCode::OK {
            answer.is_error(401, "signed_out");
        }
        answer.status == StatusCode::OK
    }

    async fn has_token(&self, token: &str) -> bool {
        let answer = self.api("GET", "/v1/me", token, None).await;
        answer.status == StatusCode::OK
    }
}

#[tokio::test]
async fn somebody_joins_and_signs_in_with_only_a_browser() {
    let community = Community::new().await;
    let owner = community
        .web_sign_in(user(0), "", Some(&community.owner_link))
        .await;
    let me = community.page("GET", "/v1/me", &owner, None).await;
    assert_eq!(me.json()["role"], "owner");
    assert!(!me.text.contains(&owner));
    let body = Some(json!({ "uses": 1, "days": 7 }));
    let made = community.page("POST", "/v1/invites", &owner, body).await;
    let link = made.json()["link"].as_str().unwrap().to_owned();

    let answer = community.try_web(user(1), "", Some(&link)).await;
    answer.goes_to("/?joined=1");
    let answer = community.try_web(user(1), "", None).await;
    answer.goes_to("/");
    // Discord's access was given back each time.
    assert_eq!(community.discord.access(), (0, 3));
    // The account is the same one as in the app.
    let (token, id) = community.sign_in(user(1), None).await;
    assert!(community.has_token(&token).await);
    let accounts = community.page("GET", "/v1/accounts", &owner, None).await;
    let accounts = accounts.json();
    assert_eq!(accounts["accounts"].as_array().unwrap().len(), 2);
    assert_eq!(accounts["accounts"][1]["id"], *id);
}

#[tokio::test]
async fn what_goes_wrong_is_one_of_a_few_words() {
    let community = Community::new().await;
    let (owner, _) = community.owner().await;
    let link = community.new_link(&owner, 1).await;
    let problem = async |number, invite: Option<&str>, word: &str| {
        let answer = community.try_web(user(number), "", invite).await;
        answer.goes_to(&format!("/?problem={word}"));
        assert!(answer.sets(WEB).is_none());
    };
    for none in [None, Some(""), Some("  ")] {
        problem(1, none, "invite_required").await;
    }
    let long = "é".repeat(200);
    for wrong in ["000000000000", "\"><script>&joined=1", &long] {
        problem(1, Some(wrong), "invite_invalid").await;
    }
    let answer = community.try_web(user(1), "", Some(&link)).await;
    answer.goes_to("/?joined=1");
    problem(2, Some(&link), "invite_invalid").await;
    // A member doesn't use an invite up, and doesn't need it to work.
    let link = community.new_link(&owner, 1).await;
    for invite in [&link, "000000000000"] {
        let answer = community.try_web(user(1), "", Some(invite)).await;
        answer.goes_to("/");
    }
    community
        .try_web(user(2), "", Some(&link))
        .await
        .goes_to("/?joined=1");

    let accounts = community.api("GET", "/v1/accounts", &owner, None).await;
    let path = accounts.json()["accounts"][1]["id"].clone();
    let path = format!("/v1/accounts/{}", path.as_str().unwrap());
    let answer = community.api("DELETE", &path, &owner, None).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let link = community.new_link(&owner, 1).await;
    problem(1, Some(&link), "blocked").await;

    let back = async |query: &str| {
        let (discord, cookie) = community.open_web("", None).await;
        let state = &fields(&discord)["state"];
        let address = format!("{PUBLIC_URL}/v1/discord/callback?{query}&state={state}");
        community.come_back(&address, &cookie).await
    };
    let answer = back("error=access_denied").await;
    answer.goes_to("/?problem=cancelled");
    for failure in [
        "error=server_error",
        "error=https://evil.example/%0d%0aset-cookie:a=b",
        "code=invented",
        "code=x&error=blocked",
        "a=b",
    ] {
        back(failure).await.goes_to("/?problem=failed");
    }
    community.discord.break_down(Some("user"));
    problem(3, None, "failed").await;
}

/// Each condition by itself, on a request that is fine otherwise.
#[tokio::test]
async fn the_cookie_counts_only_for_our_own_page() {
    let community = Community::new().await;
    let link = community.owner_link.clone();
    let web = community.web_sign_in(user(0), "", Some(&link)).await;
    let cookie = format!("{WEB}={web}");
    let request = async |method: &str, more: &[(&str, &str)]| {
        let headers = [&[("x-star-map-api", "1"), ("cookie", &*cookie)], more].concat();
        let (path, body) = match method {
            "POST" => ("/v1/invites", Some(json!({ "uses": 1, "days": 1 }))),
            "PUT" => ("/v1/ranks", Some(json!({ "order": ["officer"] }))),
            "DELETE" => ("/v1/ranks/officer", None),
            _ => ("/v1/me", None),
        };
        community.send(method, path, &headers, body).await.status
    };
    let origin = ("origin", PUBLIC_URL);
    let site = ("sec-fetch-site", "same-origin");
    let port = format!("{PUBLIC_URL}:8443");
    let usual_port = format!("{PUBLIC_URL}:443");
    let slash = format!("{PUBLIC_URL}/");
    let twice = format!("{PUBLIC_URL}, {PUBLIC_URL}");
    let foreign = [
        "null",
        "",
        "https://evil.example",
        "https://other.example.org",
        "https://example.org",
        "https://a.starmap.example.org",
        "https://starmap.example.org.evil.example",
        "http://starmap.example.org",
        "HTTPS://STARMAP.EXAMPLE.ORG",
        &port,
        &usual_port,
        &slash,
        &twice,
    ];
    for method in ["GET", "HEAD", "PUT", "POST", "DELETE"] {
        let reads = matches!(method, "GET" | "HEAD");
        for wrong in foreign {
            let status = request(method, &[("origin", wrong), site]).await;
            assert_eq!(status, 401, "{method} from {wrong:?}");
            for two in [[origin, ("origin", wrong)], [("origin", wrong), origin]] {
                let status = request(method, &[two[0], two[1], site]).await;
                assert_eq!(status, 401, "{method} from two, one {wrong:?}");
            }
        }
        assert_eq!(request(method, &[origin, origin, site]).await, 401);
        for wrong in ["same-site", "cross-site", "none", "", "Same-Origin"] {
            let status = request(method, &[origin, ("sec-fetch-site", wrong)]).await;
            assert_eq!(status, 401, "{method} {wrong:?}");
            let status = request(method, &[origin, site, ("sec-fetch-site", wrong)]).await;
            assert_eq!(status, 401, "{method} {wrong:?} as well");
        }
        // Without an origin only reading works.
        for more in [&[site][..], &[]] {
            assert_eq!(request(method, more).await == 200, reads, "{method}");
        }
        // Any other way to say who one is replaces the cookie, also a bad one.
        for other in ["", "Basic YTpi", "Bearer", &format!("Bearer {STATE}")] {
            let status = request(method, &[origin, site, ("authorization", other)]).await;
            assert_eq!(status, 401, "{method} {other:?}");
        }
    }
    // Nothing of that was done, and all of it works from our page, also in a
    // browser that is too old for the second header.
    let ranks = community.page("GET", "/v1/ranks", &web, None).await;
    assert_eq!(ranks.json()["ranks"].as_array().unwrap().len(), 2);
    let invites = community.page("GET", "/v1/invites", &web, None).await;
    assert_eq!(invites.json(), json!({ "invites": [] }));
    for (method, status) in [("GET", 200), ("POST", 200), ("PUT", 204), ("DELETE", 204)] {
        assert_eq!(request(method, &[origin, site]).await, status);
    }
    assert_eq!(request("POST", &[origin]).await, 200);

    // No page elsewhere is ever told that it may ask.
    let ask = [
        ("origin", "https://evil.example"),
        ("access-control-request-method", "DELETE"),
        ("access-control-request-headers", "x-star-map-api"),
    ];
    let answer = community.send("OPTIONS", "/v1/me", &ask, None).await;
    answer.is_error(404, "not_found");
    // Without the header that a form can't send, nothing works.
    let headers = [origin, site, ("cookie", &*cookie)];
    let answer = community.send("DELETE", "/v1/me", &headers, None).await;
    answer.is_error(400, "bad_request");
}

#[tokio::test]
async fn only_our_own_page_can_start_a_sign_in() {
    let community = Community::new().await;
    let start = async |headers: &[(&str, &str)]| {
        let body = Some(json!({ "invite": null }));
        community
            .send("POST", "/v1/web/sign-in", headers, body)
            .await
    };
    assert_eq!(start(&OWN).await.status, StatusCode::OK);
    assert_eq!(start(&OWN[..2]).await.status, StatusCode::OK);
    start(&OWN[1..]).await.is_error(400, "bad_request");
    let [api, origin, site] = OWN;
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
        let answer = start(wrong).await;
        answer.is_error(403, "not_allowed");
        assert!(answer.sets(ATTEMPT).is_none());
    }
    // A link can't start one either.
    let answer = community.page("GET", "/v1/web/sign-in", "", None).await;
    answer.is_error(404, "not_found");
    for body in [
        json!({ "invite": "x".repeat(201) }),
        json!({ "invite": 1 }),
        json!([]),
    ] {
        let body = Some(body);
        let answer = community.page("POST", "/v1/web/sign-in", "", body).await;
        answer.is_error(400, "bad_request");
    }
}

#[tokio::test]
async fn sessions_of_apps_and_browsers_cannot_stand_in_for_each_other() {
    let community = Community::new().await;
    let (token, _) = community.owner().await;
    let web = community.web_sign_in(user(0), "", None).await;
    assert!(community.has_token(&token).await && community.is_signed_in(&web).await);
    assert!(!community.has_token(&web).await);
    assert!(!community.is_signed_in(&token).await);
    // Nor does an app's token become a browser's session to replace.
    community.web_sign_in(user(0), &token, None).await;
    assert!(community.has_token(&token).await);
}

#[tokio::test]
async fn attempts_of_apps_and_browsers_end_where_they_started() {
    let community = Community::new().await;
    community.owner().await;
    let page_problem = async |back: &str, cookie: &str| {
        let answer = community.come_back(back, cookie).await;
        answer.is_page(400);
        assert!(answer.sets(WEB).is_none() && answer.text.contains("<a href=\"/\">"));
    };
    let (web, web_cookie) = community.open_web("", None).await;
    let (app, app_cookie) = community.open().await;
    let web_back = community.discord.agree(&web, user(0));
    let app_back = community.discord.agree(&app, user(0));
    // With the cookie of the other one, neither goes on.
    page_problem(&web_back, &app_cookie).await;
    page_problem(&app_back, &web_cookie).await;
    // Whatever else the address says, the attempt decides.
    let disguised = format!("{web_back}&port={PORT}&iss=x");
    let answer = community.come_back(&disguised, &web_cookie).await;
    answer.goes_to("/");
    assert!(answer.sets(WEB).is_some());
    let answer = community.come_back(&app_back, &app_cookie).await;
    assert!(answer.sets(WEB).is_none());
    let location = answer.header("location").to_owned();
    let start = format!("http://127.0.0.1:{PORT}/signed-in?code=");
    assert!(location.starts_with(&start), "{location}");
    // Both once only.
    page_problem(&web_back, &web_cookie).await;
    page_problem(&app_back, &app_cookie).await;

    // The app's code is for the app: no cookie comes of it.
    let answer = community.finish(&fields(&location)["code"], None).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(!answer.headers.contains_key("set-cookie"));
}

/// The browser keeps one cookie for attempts, that of the last one.
#[tokio::test]
async fn of_two_attempts_in_a_browser_the_last_one_works() {
    let community = Community::new().await;
    community.owner().await;
    let web = async || community.open_web("", None).await;
    let app = async || community.open().await;
    for (first, last) in [
        (web().await, web().await),
        (web().await, app().await),
        (app().await, web().await),
    ] {
        let answer = community
            .come_back(&community.discord.agree(&first.0, user(0)), &last.1)
            .await;
        answer.is_page(400);
        assert!(answer.sets(ATTEMPT).is_none(), "ends the other attempt");
        let answer = community
            .come_back(&community.discord.agree(&last.0, user(0)), &last.1)
            .await;
        assert_eq!(answer.status, StatusCode::SEE_OTHER);
    }
}

/// Neither a sign-in nor a cookie that somebody else began can be finished here.
#[tokio::test]
async fn nobody_is_signed_in_as_somebody_else() {
    let community = Community::new().await;
    community.owner().await;
    // An attacker's own sign-in, opened by the victim's browser.
    let (discord, attackers) = community.open_web("", None).await;
    let back = community.discord.agree(&discord, user(0));
    let (_, victims) = community.open_web("", None).await;
    for cookie in ["", &victims, &format!("{WEB}={STATE}")] {
        let answer = community.come_back(&back, cookie).await;
        answer.is_page(400);
        assert!(answer.sets(WEB).is_none());
    }
    // A cookie from before is never taken over.
    let cookies = format!("{attackers}; {WEB}={STATE}");
    let answer = community.come_back(&back, &cookies).await;
    answer.goes_to("/");
    let (secret, _) = answer.sets(WEB).unwrap();
    assert_ne!(secret, STATE);
    assert!(!community.is_signed_in(STATE).await);

    // An attempt also runs out.
    let (discord, cookie) = community.open_web("", None).await;
    let back = community.discord.agree(&discord, user(0));
    community.skip(PATIENCE);
    community.come_back(&back, &cookie).await.is_page(400);
}

#[tokio::test]
async fn a_browser_stays_signed_in_for_seven_days_and_has_one_session() {
    let community = Community::new().await;
    let (token, _) = community.owner().await;
    let first = community.web_sign_in(user(0), "", None).await;
    let second = community.web_sign_in(user(0), &first, None).await;
    assert!(!community.is_signed_in(&first).await);
    // One that comes to nothing leaves the session alone.
    let answer = community.try_web(user(7), &second, None).await;
    answer.goes_to("/?problem=invite_required");
    // Using it every day doesn't make it last.
    for _ in 0..6 {
        community.skip(DAY);
        assert!(community.is_signed_in(&second).await);
    }
    community.skip(DAY - 60_000);
    assert!(community.is_signed_in(&second).await);
    community.skip(60_000);
    assert!(!community.is_signed_in(&second).await);
    assert!(community.has_token(&token).await);
    let now = community.app.now();
    let tidied = community
        .app
        .store()
        .run(move |database| database.tidy(now));
    tidied.await.unwrap();
    assert!(community.has_token(&token).await);
}

#[tokio::test]
async fn browsers_and_apps_have_a_limit_each() {
    let community = Community::new().await;
    let mut apps = vec![community.owner().await.0];
    for _ in 1..20 {
        apps.push(community.sign_in(user(0), None).await.0);
    }
    let mut browsers = Vec::new();
    for _ in 0..6 {
        browsers.push(community.web_sign_in(user(0), "", None).await);
        community.skip(1000);
    }
    assert!(!community.is_signed_in(&browsers[0]).await);
    for browser in &browsers[1..] {
        assert!(community.is_signed_in(browser).await);
    }
    for app in &apps {
        assert!(community.has_token(app).await);
    }
    community.skip(DAY);
    for _ in 0..20 {
        community.sign_in(user(0), None).await;
    }
    for app in &apps {
        assert!(!community.has_token(app).await);
    }
    assert!(community.is_signed_in(&browsers[1]).await);
}

#[tokio::test]
async fn signing_out_ends_the_cookie_too() {
    let community = Community::new().await;
    let (token, _) = community.owner().await;
    let link = community.new_link(&token, 5).await;
    let sign_in = async || community.web_sign_in(user(1), "", Some(&link)).await;
    let ends = |answer: &Answer| {
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        let expected = "Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict";
        assert_eq!(answer.sets(WEB), Some((String::new(), expected.into())));
    };
    let (one, other) = (sign_in().await, sign_in().await);
    ends(&community.page("DELETE", "/v1/session", &one, None).await);
    assert!(!community.is_signed_in(&one).await && community.is_signed_in(&other).await);

    let (app, id) = community.sign_in(user(1), None).await;
    ends(&community.page("DELETE", "/v1/sessions", &other, None).await);
    assert!(!community.is_signed_in(&other).await && !community.has_token(&app).await);
    // The app ends those of browsers as well, and gets no cookie.
    let (app, _) = community.sign_in(user(1), None).await;
    let web = sign_in().await;
    let answer = community.api("DELETE", "/v1/sessions", &app, None).await;
    assert!(answer.sets(WEB).is_none());
    assert!(!community.is_signed_in(&web).await);

    let web = sign_in().await;
    let path = format!("/v1/accounts/{id}");
    community.api("DELETE", &path, &token, None).await;
    assert!(!community.is_signed_in(&web).await);
    let path = format!("/v1/blocked/{id}");
    community.api("DELETE", &path, &token, None).await;
    let web = sign_in().await;
    ends(&community.page("DELETE", "/v1/me", &web, None).await);
    assert!(!community.is_signed_in(&web).await);
}

#[tokio::test]
async fn the_pages_are_filled_in_safely() {
    let name = "{title}\"><script>x('{description}')</script>&{community}";
    let community = Community::with(name, "on").await;
    let shown = text::escape(name);
    let home = community.send("GET", "/", &[], None).await;
    let invite = community
        .send("GET", "/invite/000000000000", &[], None)
        .await;
    for (page, title) in [
        (&home, shown.clone()),
        (&invite, format!("You&#39;re invited to {shown}")),
    ] {
        page.is_page(200);
        assert!(page.text.contains(&format!("<title>{title}</title>")));
        assert!(page.text.contains(&format!("content=\"{title}\"")));
        let rest = page.text.replace(&shown, "");
        for wrong in ["{title}", "{description}", "{community}", "x("] {
            assert!(!rest.contains(wrong), "{wrong}");
        }
        // No script or style of its own, which the policy would refuse.
        assert!(!page.text.contains("<style") && !page.text.contains(" style="));
        for script in page.text.split("<script").skip(1) {
            let script = script.split_once('>').unwrap();
            assert!(script.0.contains("src=\"") && script.1.starts_with("</script>"));
        }
        assert_eq!(
            page.header("content-security-policy"),
            "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; \
             connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; \
             frame-ancestors 'none'; require-trusted-types-for 'script'; trusted-types 'none'"
        );
        assert_eq!(page.header("cross-origin-opener-policy"), "same-origin");
        assert_eq!(page.header("cross-origin-resource-policy"), "same-origin");
        assert!(page.header("permissions-policy").contains("camera=()"));
        assert!(!page.headers.contains_key("set-cookie"));
    }
    assert_ne!(home.text, invite.text);
}

/// The database isn't even asked, so the time it takes tells nothing either.
#[tokio::test]
async fn the_page_for_an_invite_tells_nothing_about_it() {
    let community = Community::new().await;
    let works = community.owner_link.strip_prefix(PUBLIC_URL).unwrap();
    let path = community.folder.0.join("community.db");
    let other = rusqlite::Connection::open(path).unwrap();
    other
        .execute_batch("ALTER TABLE invites RENAME TO hidden")
        .unwrap();
    let page = community.send("GET", works, &[], None).await;
    page.is_page(200);
    for code in [
        "000000000000",
        "x",
        "%FF",
        "%3Cscript%3E",
        &"9".repeat(3000),
    ] {
        let path = format!("/invite/{code}");
        let other = community.send("GET", &path, &[], None).await;
        assert_eq!((other.status, &other.text), (page.status, &page.text));
        assert_eq!(other.headers, page.headers);
    }
    // Nor does starting to sign in with it.
    let (discord, _) = community.open_web("", Some(works)).await;
    let (wrong, _) = community.open_web("", Some("000000000000")).await;
    assert_eq!(discord.len(), wrong.len());
}

#[tokio::test]
async fn the_files_of_the_page_are_served_and_can_be_kept() {
    let community = Community::new().await;
    for (path, kind, caching) in [
        ("/portal.js", "text/javascript; charset=utf-8", "no-cache"),
        (
            "/community-panel.js",
            "text/javascript; charset=utf-8",
            "no-cache",
        ),
        ("/hauls.js", "text/javascript; charset=utf-8", "no-cache"),
        (
            "/haul-text.js",
            "text/javascript; charset=utf-8",
            "no-cache",
        ),
        (
            "/operations-panel.js",
            "text/javascript; charset=utf-8",
            "no-cache",
        ),
        (
            "/operation-text.js",
            "text/javascript; charset=utf-8",
            "no-cache",
        ),
        (
            "/private-account.js",
            "text/javascript; charset=utf-8",
            "no-cache",
        ),
        ("/portal.css", "text/css; charset=utf-8", "no-cache"),
        (
            "/fonts/barlow-400.woff2",
            "font/woff2",
            "public, max-age=2592000",
        ),
        (
            "/fonts/barlow-500.woff2",
            "font/woff2",
            "public, max-age=2592000",
        ),
        (
            "/fonts/barlow-600.woff2",
            "font/woff2",
            "public, max-age=2592000",
        ),
        (
            "/fonts/barlow-condensed-600.woff2",
            "font/woff2",
            "public, max-age=2592000",
        ),
    ] {
        let status = async |tag: &str| {
            let headers = [("if-none-match", tag)];
            let answer = community.send("GET", path, &headers, None).await;
            answer.status.as_u16()
        };
        let answer = community.send("HEAD", path, &[], None).await;
        assert_eq!(answer.status, StatusCode::OK, "{path}");
        assert_eq!(answer.header("content-type"), kind);
        assert_eq!(answer.header("cache-control"), caching);
        let tag = answer.header("etag");
        assert_eq!(status(tag).await, 304);
        assert_eq!(status(&format!("\"a\", W/{tag}")).await, 304);
        assert_eq!(status("\"a\"").await, 200);
    }
    for path in [
        "/fonts/",
        "/fonts/../portal.js",
        "/portal/portal.js",
        "/index.html",
    ] {
        let answer = community.send("GET", path, &[], None).await;
        answer.is_error(404, "not_found");
    }
}

#[tokio::test]
async fn without_the_portal_nothing_of_it_is_there() {
    let community = Community::with("Test", "on").await;
    let link = community.owner_link.clone();
    let web = community.web_sign_in(user(0), "", Some(&link)).await;
    assert!(community.is_signed_in(&web).await);
    let (token, _) = community.sign_in(user(0), None).await;

    // The same data, after a restart with the setting changed.
    let off = Community::with("Test", "off").await;
    let database = Database::open(&community.folder.0, unix_time()).unwrap();
    let mut off = off;
    Arc::get_mut(&mut off.app).unwrap().store = Store::new(database);
    assert!(off.has_token(&token).await);
    assert!(!off.is_signed_in(&web).await);
    for path in [
        "/",
        "/portal.js",
        "/community-panel.js",
        "/hauls.js",
        "/haul-text.js",
        "/operations-panel.js",
        "/operation-text.js",
        "/private-account.js",
        "/portal.css",
        "/fonts/barlow-400.woff2",
    ] {
        let answer = off.send("GET", path, &[], None).await;
        answer.is_error(404, "not_found");
    }
    let body = Some(json!({ "invite": null }));
    let answer = off.page("POST", "/v1/web/sign-in", "", body).await;
    answer.is_error(404, "not_found");
    let status = off.send("GET", "/v1/status", &[], None).await;
    assert_eq!(status.json()["portal"], false);
    let page = off.send("GET", "/invite/000000000000", &[], None).await;
    page.is_page(200);
    assert!(page.text.contains("Paste the address of this page there."));
    // At its start, a server without the page ends the browsers' sessions.
    let ended = off.app.store().run(move |database| {
        database.end_web_sessions()?;
        let web = secrets::hash(&web);
        assert_eq!(
            database.web_session(&web, unix_time()),
            Err(Problem::SignedOut)
        );
        Ok(())
    });
    ended.await.unwrap();
    assert!(off.has_token(&token).await);
    // The app still signs in, and a failure doesn't point to a page.
    off.sign_in(user(0), None).await;
    let address = format!("{PUBLIC_URL}/v1/discord/callback");
    let answer = off.come_back(&address, "").await;
    answer.is_page(400);
    assert!(!answer.text.contains("<a "));
}

/// Everything the page asks for when it is opened, for several members behind
/// one address at the same moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_few_members_can_open_the_page_together() {
    let community = Arc::new(Community::new().await);
    let link = community.owner_link.clone();
    let web = community.web_sign_in(user(0), "", Some(&link)).await;
    let cookie = format!("{WEB}={web}");
    let files = [
        "/",
        "/portal.js",
        "/community-panel.js",
        "/hauls.js",
        "/haul-text.js",
        "/operations-panel.js",
        "/operation-text.js",
        "/private-account.js",
        "/portal.css",
        "/fonts/barlow-400.woff2",
        "/fonts/barlow-500.woff2",
        "/fonts/barlow-600.woff2",
        "/fonts/barlow-condensed-600.woff2",
    ];
    let api = ["/v1/status", "/v1/me", "/v1/invites", "/v1/accounts"];
    let mut opening = Vec::new();
    for _ in 0..4 {
        for path in files.into_iter().chain(api) {
            let (community, cookie) = (community.clone(), cookie.clone());
            opening.push(tokio::spawn(async move {
                let headers = [&OWN[..], &[("cookie", &*cookie)]].concat();
                let answer = community.send_from("7.7.7.7", "GET", path, &headers, None);
                (path, answer.await.status)
            }));
        }
    }
    for opened in opening {
        let (path, status) = opened.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{path}");
    }
}
