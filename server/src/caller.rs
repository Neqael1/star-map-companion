//! Who a request comes from: the app with its key, or a browser with a cookie.
//!
//! A browser sends the cookie along with whatever any page makes it ask for, so
//! the cookie only counts if the request comes from our own page. That is
//! decided here and nowhere else.

use std::{convert::Infallible, sync::Arc};

use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, HeaderName, Method, header, request::Parts},
};

use crate::{
    config::Config,
    problem::Problem,
    secrets::{self, Hash},
    web::App,
};

/// `__Host-` keeps other hosts of the same domain from setting these.
pub const WEB_COOKIE: &str = "__Host-star-map-web";
pub const ATTEMPT_COOKIE: &str = "__Host-star-map-sign-in";
pub const KNOWN_COOKIE: &str = "__Host-star-map-known";

const FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");

/// The hash of the secret that the request came with. Whether there is such a
/// session, and of this kind, is for the database to say.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Caller {
    Nobody,
    App(Hash),
    Web(Hash),
}

impl Caller {
    fn read(method: &Method, headers: &HeaderMap, config: &Config) -> Self {
        if headers.contains_key(header::AUTHORIZATION) {
            return bearer(headers).map_or(Self::Nobody, Self::App);
        }
        // Without the portal, no browser is signed in.
        if !config.portal || !is_from_our_page(method, headers, config) {
            return Self::Nobody;
        }
        cookie(headers, WEB_COOKIE)
            .filter(|secret| secrets::is_well_formed(secret))
            .map_or(Self::Nobody, |secret| Self::Web(secrets::hash(secret)))
    }
}

impl FromRequestParts<Arc<App>> for Caller {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Infallible> {
        Ok(Self::read(&parts.method, &parts.headers, app.config()))
    }
}

/// A request that our own page sent, whether or not somebody is signed in.
pub struct Portal(pub Caller);

impl FromRequestParts<Arc<App>> for Portal {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Problem> {
        let (method, headers) = (&parts.method, &parts.headers);
        if headers.contains_key(header::AUTHORIZATION)
            || !is_from_our_page(method, headers, app.config())
        {
            return Err(Problem::NotAllowed(
                "Open this community's own page to sign in.",
            ));
        }
        Ok(Self(Caller::read(method, headers, app.config())))
    }
}

/// The hash of the secret that a browser got for a password that was right. It
/// signs nobody in. Whether it is worth anything is for the database to say.
pub struct Known(pub Option<Hash>);

impl<State: Sync> FromRequestParts<State> for Known {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &State) -> Result<Self, Infallible> {
        let secret = cookie(&parts.headers, KNOWN_COOKIE);
        let secret = secret.filter(|secret| secrets::is_well_formed(secret));
        Ok(Self(secret.map(secrets::hash)))
    }
}

/// Browsers write these headers themselves; no page can. Another host of the
/// same domain is `same-site`, and may belong to somebody else.
fn is_from_our_page(method: &Method, headers: &HeaderMap, config: &Config) -> bool {
    let is_only = |name: HeaderName, expected: &str| {
        let mut values = headers.get_all(name).iter();
        values.next().is_some_and(|value| value == expected) && values.next().is_none()
    };
    let reads = matches!(*method, Method::GET | Method::HEAD);
    // Browsers leave the origin out when a page reads from its own server.
    let origin =
        is_only(header::ORIGIN, &config.origin) || reads && !headers.contains_key(header::ORIGIN);
    // Older browsers don't send this one at all.
    let site = is_only(FETCH_SITE, "same-origin") || !headers.contains_key(FETCH_SITE);
    origin && site
}

fn bearer(headers: &HeaderMap) -> Option<Hash> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let usable = scheme.eq_ignore_ascii_case("bearer") && secrets::is_well_formed(token);
    usable.then(|| secrets::hash(token))
}

/// Other hosts of the same domain can add cookies of their own to a request, so
/// one that isn't plain text must not hide ours.
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .flat_map(|cookies| cookies.as_bytes().split(|byte| *byte == b';'))
        .filter_map(|cookie| std::str::from_utf8(cookie.trim_ascii()).ok())
        .find_map(|cookie| cookie.strip_prefix(name)?.strip_prefix('='))
}

/// For an answer that sets a cookie, or with no value and no time ends it.
pub fn set_cookie(name: &str, value: &str, seconds: u64, same_site: &str) -> String {
    format!("{name}={value}; Path=/; Max-Age={seconds}; HttpOnly; Secure; SameSite={same_site}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_cookies_never_hide_or_replace_ours() {
        let read = |lines: &[&[u8]]| {
            let mut headers = HeaderMap::new();
            for line in lines {
                headers.append(header::COOKIE, line.to_vec().try_into().unwrap());
            }
            cookie(&headers, WEB_COOKIE).map(str::to_owned)
        };
        let ours: &[u8] = b"__Host-star-map-web=ours";
        assert_eq!(read(&[ours]).as_deref(), Some("ours"));
        // Set for the whole domain by another host of it.
        let odd = [b"theme=\xe9; a=\xc3\xa9; ", ours, b"; b=\xff"].concat();
        assert_eq!(read(&[&odd]).as_deref(), Some("ours"));
        assert_eq!(read(&[b"theme=\xe9", ours]).as_deref(), Some("ours"));
        // Browsers don't let others set our name, but do let them set these.
        let spaced = "\u{2003}__Host-star-map-web=theirs; ".as_bytes();
        assert_eq!(read(&[spaced]), None);
        assert_eq!(read(&[&[spaced, ours].concat()]).as_deref(), Some("ours"));
        assert_eq!(read(&[b"__Host-star-map-web2=theirs"]), None);
    }
}
