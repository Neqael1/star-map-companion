//! The page where members sign in with any browser, and those for signing in to
//! the app and for setting a new password. Their files are part of the program;
//! `portal/` has them.

use axum::{
    Router,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};

use crate::{secrets, text};

const DOCUMENT: &str = include_str!("portal/index.html");
const SIGN_IN: &str = include_str!("portal/sign-in.html");
const RESET: &str = include_str!("portal/reset.html");
const SCRIPT: &str = "text/javascript; charset=utf-8";
const FONT: &str = "font/woff2";

/// Which pages need a file.
#[derive(Clone, Copy)]
enum For {
    Portal,
    /// Those for private accounts, which are also there without the portal.
    Private,
    All,
}

/// Address, type, content and use.
const FILES: [(&str, &str, &[u8], For); 14] = [
    (
        "/portal.js",
        SCRIPT,
        include_bytes!("portal/portal.js"),
        For::Portal,
    ),
    (
        "/community-panel.js",
        SCRIPT,
        include_bytes!("portal/community-panel.js"),
        For::Portal,
    ),
    (
        "/hauls.js",
        SCRIPT,
        include_bytes!("portal/hauls.js"),
        For::Portal,
    ),
    (
        "/haul-text.js",
        SCRIPT,
        include_bytes!("portal/haul-text.js"),
        For::Portal,
    ),
    (
        "/operations-panel.js",
        SCRIPT,
        include_bytes!("portal/operations-panel.js"),
        For::Portal,
    ),
    (
        "/operation-text.js",
        SCRIPT,
        include_bytes!("portal/operation-text.js"),
        For::Portal,
    ),
    (
        "/private-account.js",
        SCRIPT,
        include_bytes!("portal/private-account.js"),
        For::All,
    ),
    (
        "/sign-in.js",
        SCRIPT,
        include_bytes!("portal/sign-in.js"),
        For::Private,
    ),
    (
        "/reset.js",
        SCRIPT,
        include_bytes!("portal/reset.js"),
        For::Private,
    ),
    (
        "/portal.css",
        "text/css; charset=utf-8",
        include_bytes!("portal/portal.css"),
        For::All,
    ),
    (
        "/fonts/barlow-400.woff2",
        FONT,
        include_bytes!("portal/fonts/barlow-400.woff2"),
        For::All,
    ),
    (
        "/fonts/barlow-500.woff2",
        FONT,
        include_bytes!("portal/fonts/barlow-500.woff2"),
        For::All,
    ),
    (
        "/fonts/barlow-600.woff2",
        FONT,
        include_bytes!("portal/fonts/barlow-600.woff2"),
        For::All,
    ),
    (
        "/fonts/barlow-condensed-600.woff2",
        FONT,
        include_bytes!("portal/fonts/barlow-condensed-600.woff2"),
        For::All,
    ),
];

/// The page may only use what comes from this server, and can't turn text into
/// HTML or script.
const CONTENT_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
     font-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; \
     form-action 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'; \
     trusted-types 'none'";

/// All a page could ask for that this one doesn't need.
const PERMISSIONS: &str = "accelerometer=(), camera=(), clipboard-read=(), \
     clipboard-write=(self), display-capture=(), geolocation=(), gyroscope=(), hid=(), \
     magnetometer=(), microphone=(), midi=(), payment=(), publickey-credentials-get=(), \
     screen-wake-lock=(), serial=(), usb=()";

/// What tells browsers how to treat the page. The rest is added to every answer.
const HEADERS: [(HeaderName, &str); 4] = [
    (header::CONTENT_SECURITY_POLICY, CONTENT_POLICY),
    (
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    ),
    (
        HeaderName::from_static("cross-origin-resource-policy"),
        "same-origin",
    ),
    (HeaderName::from_static("permissions-policy"), PERMISSIONS),
];

/// The addresses of the pages that are turned on, and of their files. The pages
/// for an invite and for a new password are made without looking at the code, so
/// that they can't give away whether it works.
pub fn routes<S: Clone + Send + Sync + 'static>(
    community: &str,
    portal: bool,
    private: bool,
) -> Router<S> {
    let show = |document: String| get(async move || (HEADERS, Html(document)));
    let mut routes = Router::new();
    if portal {
        let home = document(
            DOCUMENT,
            community,
            community,
            &format!("Sign in to {community}, a private community of Star Citizen players."),
            private,
        );
        let invite = document(
            DOCUMENT,
            community,
            &format!("You're invited to {community}"),
            if private {
                "Join this private community of Star Citizen players."
            } else {
                "Join this private community of Star Citizen players with your Discord account."
            },
            private,
        );
        routes = routes
            .route("/", show(home))
            .route("/invite/{code}", show(invite));
    }
    if private {
        let reset = document(
            RESET,
            community,
            &format!("Set a new password for {community}"),
            &format!("For your private account in {community}."),
            private,
        );
        routes = routes.route("/reset/{code}", show(reset));
    }
    for (path, kind, content, used) in FILES {
        let needed = match used {
            For::Portal => portal,
            For::Private => private,
            For::All => portal || private,
        };
        if !needed {
            continue;
        }
        let tag = format!("\"{}\"", secrets::fingerprint(content));
        routes = routes.route(
            path,
            get(async move |headers: HeaderMap| file(kind, content, &tag, &headers)),
        );
    }
    routes
}

/// The page the app opens. It reads for itself what the app put in its address.
pub fn sign_in_page(community: &str) -> Response {
    let page = document(
        SIGN_IN,
        community,
        &format!("Sign in to {community}"),
        &format!("Sign in to {community} for Star Map Companion."),
        true,
    );
    (HEADERS, Html(page)).into_response()
}

fn document(
    template: &str,
    community: &str,
    title: &str,
    description: &str,
    private: bool,
) -> String {
    let values = [
        ("{private}", if private { "on" } else { "off" }),
        ("{title}", title),
        ("{description}", description),
        ("{community}", community),
    ]
    .map(|(name, value)| (name, text::escape(value)));
    fill(template, &values)
}

/// Put the values in the place of their names, in one pass: a name inside a
/// value stays what it is.
fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut filled = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let (before, from) = rest.split_at(start);
        filled.push_str(before);
        let found = values.iter().find(|(name, _)| from.starts_with(name));
        let (put, length) = match found {
            Some((name, value)) => (value.as_str(), name.len()),
            None => ("{", 1),
        };
        filled.push_str(put);
        rest = &from[length..];
    }
    filled.push_str(rest);
    filled
}

/// Fonts never change. The others do with an update, so browsers ask each time
/// whether theirs is still the same.
fn file(kind: &'static str, content: &'static [u8], tag: &str, asked: &HeaderMap) -> Response {
    let caching = if kind == FONT {
        "public, max-age=2592000"
    } else {
        "no-cache"
    };
    let tag_header = HeaderValue::from_str(tag).expect("base64 fits in a header");
    let headers = [
        (header::CACHE_CONTROL, HeaderValue::from_static(caching)),
        (header::ETAG, tag_header),
    ];
    // A proxy that compresses the file marks the tag as weak with `W/`.
    let has_it = asked
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|tags| tags.to_str().ok())
        .flat_map(|tags| tags.split(','))
        .any(|known| known.trim().trim_start_matches("W/") == tag);
    if has_it {
        return (StatusCode::NOT_MODIFIED, HEADERS, headers).into_response();
    }
    let kind = [(header::CONTENT_TYPE, kind)];
    (HEADERS, headers, kind, content).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_put_in_once_and_never_read_as_names() {
        let values = [
            ("{title}", "a {community} {title} {".to_owned()),
            ("{community}", "{title}".to_owned()),
        ];
        assert_eq!(
            fill("{title}|{community}|{other}|{{title}|é{", &values),
            "a {community} {title} {|{title}|{other}|{a {community} {title} {|é{"
        );
        assert_eq!(fill("", &values), "");
    }
}
