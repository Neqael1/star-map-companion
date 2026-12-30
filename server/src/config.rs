//! Settings from the environment. A wrong one stops the server with a sentence
//! that says what to change.

use std::{env, fs, net::SocketAddr, path::PathBuf};

use axum::http::Uri;

use crate::{discord::Discord, github::Repository, limits::Proxies, text};

const PRIVATE_NETWORKS: &str =
    "127.0.0.0/8, 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, ::1, fc00::/7";

pub struct Config {
    /// Where players reach the server, without a slash at the end.
    pub public_url: String,
    /// The same as a browser writes it where a request comes from: without the
    /// port that goes without saying.
    pub origin: String,
    pub name: String,
    /// Whether members can also use a browser instead of the app.
    pub portal: bool,
    /// Whether players can also have an account with only a username and a
    /// password.
    pub private: bool,
    pub listen: SocketAddr,
    pub data: PathBuf,
    pub proxies: Proxies,
    pub discord: Discord,
    /// Where feedback reports from players go, if anywhere.
    pub feedback: Option<Repository>,
}

/// Looks a setting up by name. Tests use their own instead of the environment.
type Settings<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A setting that is present but empty counts as missing, because that is what
/// `${NAME:-}` in a compose file gives.
pub fn environment(name: &str) -> Option<String> {
    let value = env::var(name).ok()?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

impl Config {
    pub fn read(settings: Settings) -> Result<Self, String> {
        let public_url = public_url(settings)?;
        let client_id = settings("DISCORD_CLIENT_ID").ok_or(
            "DISCORD_CLIENT_ID is missing. It is the Client ID on the OAuth2 page of your \
             application at https://discord.com/developers/applications.",
        )?;
        if !client_id.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(
                "DISCORD_CLIENT_ID must be only digits. In a compose file, put it in quotes."
                    .into(),
            );
        }
        let discord = Discord::new(client_id, client_secret(settings)?, &public_url);
        #[cfg(feature = "test-discord")]
        let discord = match settings("TEST_DISCORD_URL") {
            Some(url) => discord.replaced_by(&url)?,
            None => discord,
        };
        let feedback = feedback(settings)?;
        #[cfg(feature = "test-discord")]
        let feedback = match settings("TEST_GITHUB_URL") {
            Some(url) => feedback.map(|it| it.replaced_by(&url)).transpose()?,
            None => feedback,
        };
        let name = settings("SERVER_NAME").map(|name| text::clean(&name, 60));
        Ok(Self {
            origin: origin(&public_url),
            public_url,
            portal: is_on(settings, "WEB_PORTAL")?,
            private: private(settings)?,
            name: name
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "Star Map community".into()),
            listen: listen(settings)?,
            data: data(settings),
            proxies: Proxies::parse(
                settings("TRUSTED_PROXIES")
                    .as_deref()
                    .unwrap_or(PRIVATE_NETWORKS),
                settings("CLIENT_IP_HEADER").as_deref(),
            )?,
            discord,
            feedback,
        })
    }
}

fn is_on(settings: Settings, name: &str) -> Result<bool, String> {
    match settings(name).as_deref() {
        None | Some("on") => Ok(true),
        Some("off") => Ok(false),
        Some(_) => Err(format!("{name} must be \"on\" or \"off\", in quotes.")),
    }
}

pub fn private(settings: Settings) -> Result<bool, String> {
    is_on(settings, "PASSWORD_SIGN_IN")
}

pub fn data(settings: Settings) -> PathBuf {
    settings("DATA_DIR")
        .unwrap_or_else(|| "/data".into())
        .into()
}

pub fn listen(settings: Settings) -> Result<SocketAddr, String> {
    settings("LISTEN")
        .unwrap_or_else(|| "0.0.0.0:8080".into())
        .parse()
        .map_err(|_| "LISTEN must be an IP address and a port, such as 0.0.0.0:8080.".into())
}

pub fn public_url(settings: Settings) -> Result<String, String> {
    let text = settings("PUBLIC_URL").ok_or(
        "PUBLIC_URL is missing. It is the address players use, such as https://starmap.example.org.",
    )?;
    let wrong = || {
        "PUBLIC_URL must be only https:// and a host name, such as https://starmap.example.org."
            .to_owned()
    };
    let url: Uri = text.parse().map_err(|_| wrong())?;
    let (Some(scheme), Some(authority)) = (url.scheme_str(), url.authority()) else {
        return Err(wrong());
    };
    let here = matches!(authority.host(), "127.0.0.1" | "localhost");
    let secure = scheme == "https" || scheme == "http" && here;
    let bare = url.path() == "/" && url.query().is_none() && !text.contains(['#', '@']);
    if !secure || !bare || authority.host().is_empty() {
        return Err(wrong());
    }
    Ok(format!("{scheme}://{authority}").to_ascii_lowercase())
}

fn origin(public_url: &str) -> String {
    let usual_port = if public_url.starts_with("https:") {
        ":443"
    } else {
        ":80"
    };
    let origin = public_url.strip_suffix(usual_port);
    origin.unwrap_or(public_url).to_owned()
}

/// A secret from the setting `name`, or from the file that `name` with `_FILE`
/// at its end says. No error shows it.
fn secret(settings: Settings, name: &str) -> Result<Option<String>, String> {
    let file = format!("{name}_FILE");
    match (settings(name), settings(&file)) {
        (Some(_), Some(_)) => Err(format!("Set either {name} or {file}, not both.")),
        (None, Some(path)) => {
            let secret = fs::read_to_string(&path)
                .map_err(|error| format!("{file} ({path}) could not be read: {error}."))?;
            Ok(Some(secret.trim().to_owned()))
        }
        (secret, None) => Ok(secret),
    }
}

fn client_secret(settings: Settings) -> Result<String, String> {
    let secret = secret(settings, "DISCORD_CLIENT_SECRET")?.ok_or(
        "DISCORD_CLIENT_SECRET is missing. Set it, or set DISCORD_CLIENT_SECRET_FILE to a file \
         that holds it.",
    )?;
    if secret.is_empty() || !secret.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(
            "The Discord client secret must be one line, copied from the OAuth2 page of your \
             application."
                .into(),
        );
    }
    Ok(secret)
}

fn feedback(settings: Settings) -> Result<Option<Repository>, String> {
    let token = secret(settings, "FEEDBACK_TOKEN")?;
    match (settings("FEEDBACK_REPOSITORY"), token) {
        (None, None) => Ok(None),
        (Some(name), Some(token)) => Repository::new(name, &token).map(Some),
        (Some(_), None) => Err(
            "FEEDBACK_TOKEN is missing. Set it, or set FEEDBACK_TOKEN_FILE to a file that holds \
             it. Without feedback reports, take FEEDBACK_REPOSITORY away."
                .into(),
        ),
        (None, Some(_)) => Err(
            "FEEDBACK_REPOSITORY is missing. It is the private repository for feedback reports, \
             such as octocat/feedback. Without them, take the token away."
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &[(&str, &str)] = &[
        ("PUBLIC_URL", "https://starmap.example.org"),
        ("DISCORD_CLIENT_ID", "123456789012345678"),
        ("DISCORD_CLIENT_SECRET", "a-secret"),
    ];

    fn read(changes: &[(&str, &str)]) -> Result<Config, String> {
        Config::read(&|name| {
            let value = changes.iter().chain(GOOD).find(|(known, _)| *known == name);
            value
                .map(|(_, value)| value.to_string())
                .filter(|value| !value.is_empty())
        })
    }

    #[test]
    fn three_settings_are_enough() {
        let config = read(&[]).unwrap_or_else(|problem| panic!("{problem}"));
        assert_eq!(config.public_url, "https://starmap.example.org");
        assert_eq!(config.listen, "0.0.0.0:8080".parse().unwrap());
        assert_eq!(config.data, PathBuf::from("/data"));
        assert_eq!(config.name, "Star Map community");
        assert!(config.portal && config.private);
    }

    #[test]
    fn a_wrong_setting_is_named_without_showing_the_secret() {
        for (name, value) in [
            ("PUBLIC_URL", ""),
            ("DISCORD_CLIENT_ID", ""),
            ("DISCORD_CLIENT_ID", "1.2e17"),
            ("DISCORD_CLIENT_SECRET", ""),
            ("DISCORD_CLIENT_SECRET_FILE", "/etc/hostname"),
            ("LISTEN", "8080"),
            ("TRUSTED_PROXIES", "nginx"),
            ("CLIENT_IP_HEADER", "a b"),
            ("WEB_PORTAL", "false"),
            ("PASSWORD_SIGN_IN", "yes"),
        ] {
            let problem = read(&[(name, value)]).err().unwrap();
            assert!(problem.contains(name), "{problem}");
            assert!(!problem.contains("a-secret"), "{problem}");
        }
        let problem = read(&[("DISCORD_CLIENT_SECRET", "two words")]).err();
        assert!(!problem.unwrap().contains("two words"));
    }

    #[test]
    fn feedback_needs_a_repository_and_a_token_or_neither() {
        let read = |changes: &[(&str, &str)]| read(changes).map(|config| config.feedback);
        assert!(read(&[]).unwrap_or_else(|e| panic!("{e}")).is_none());
        let folder = crate::folder::Folder::new();
        let file = folder.0.join("token");
        fs::write(&file, "github_pat_secret\n").unwrap();
        let file = file.to_str().unwrap();
        let name = ("FEEDBACK_REPOSITORY", "octocat/feedback");
        let token = ("FEEDBACK_TOKEN", "github_pat_secret");
        for right in [token, ("FEEDBACK_TOKEN_FILE", file)] {
            let feedback = read(&[name, right]).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(feedback.unwrap().name(), "octocat/feedback");
        }
        for (wrong, named) in [
            (vec![name], "FEEDBACK_TOKEN "),
            (vec![token], "FEEDBACK_REPOSITORY "),
            (
                vec![name, token, ("FEEDBACK_TOKEN_FILE", file)],
                "FEEDBACK_TOKEN_FILE",
            ),
            (
                vec![name, ("FEEDBACK_TOKEN_FILE", "/nowhere")],
                "FEEDBACK_TOKEN_FILE",
            ),
            (
                vec![name, ("FEEDBACK_TOKEN", "github_pat_secret 2")],
                "FEEDBACK_TOKEN ",
            ),
            (
                vec![("FEEDBACK_REPOSITORY", "feedback"), token],
                "FEEDBACK_REPOSITORY ",
            ),
        ] {
            let problem = read(&wrong).err().unwrap();
            assert!(problem.contains(named), "{problem}");
            assert!(!problem.contains("secret"), "{problem}");
        }
    }

    #[test]
    fn the_portal_and_private_accounts_can_be_turned_off() {
        let read = |name, value| read(&[(name, value)]).unwrap_or_else(|e| panic!("{e}"));
        for (value, on) in [("on", true), ("off", false)] {
            let config = read("WEB_PORTAL", value);
            assert_eq!((config.portal, config.private), (on, true));
            let config = read("PASSWORD_SIGN_IN", value);
            assert_eq!((config.portal, config.private), (true, on));
        }
    }

    #[test]
    fn the_origin_is_what_browsers_send() {
        for (url, origin) in [
            ("https://A.example/", "https://a.example"),
            ("https://a.example:443", "https://a.example"),
            ("https://a.example:8443", "https://a.example:8443"),
            ("https://a.example:80", "https://a.example:80"),
            ("http://localhost:80", "http://localhost"),
        ] {
            let config = read(&[("PUBLIC_URL", url)]).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(config.origin, origin);
        }
    }

    #[test]
    fn the_public_address_is_https_and_only_a_host() {
        let url = |value: &str| read(&[("PUBLIC_URL", value)]).map(|config| config.public_url);
        assert_eq!(url("https://A.example/").unwrap(), "https://a.example");
        assert_eq!(
            url("https://a.example:8443").unwrap(),
            "https://a.example:8443"
        );
        assert_eq!(
            url("http://127.0.0.1:5100").unwrap(),
            "http://127.0.0.1:5100"
        );
        for wrong in [
            "a.example",
            "http://a.example",
            "http://localhost.example",
            "ftp://a.example",
            "https://a.example/map",
            "https://a.example/?a=b",
            "https://a.example/#a",
            "https://me@a.example",
        ] {
            assert!(url(wrong).is_err(), "{wrong}");
        }
    }
}
