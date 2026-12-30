//! The community server for Star Map Companion: who belongs to a community,
//! and which of their devices are signed in.

mod caller;
mod config;
mod discord;
mod feedback;
mod github;
mod guessable;
mod guesses;
mod https;
mod limits;
mod live;
mod passwords;
mod pending;
mod portal;
mod problem;
mod secrets;
mod serve;
mod store;
mod text;
mod web;

#[cfg(test)]
#[path = "../tests/common/discord.rs"]
mod fake_discord;
#[cfg(test)]
#[path = "../tests/common/github.rs"]
mod fake_github;
#[cfg(test)]
#[path = "../tests/common/folder.rs"]
mod folder;

use std::{
    env,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use tokio::{
    net::TcpListener,
    runtime::Runtime,
    select,
    signal::unix::{SignalKind, signal},
    time::sleep,
};

use crate::{
    config::{Config, environment},
    problem::Problem,
    store::{Database, Invite, Lock},
    web::{App, unix_time},
};

const USAGE: &str = "\
Usage: star-map-server             run the server
       star-map-server owner-invite    make a new invite link for an owner
       star-map-server owners          list the owners and their IDs
       star-map-server end-owner <id>  make an owner a plain member
       star-map-server reset-password <id or username>
                                       make a link to set a new password
       star-map-server restore         list the backups
       star-map-server restore <name>  go back to a backup
       star-map-server healthcheck     ask the running server if it is well
       star-map-server --version";
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
const UPKEEP_EVERY: Duration = Duration::from_secs(60 * 60);

fn main() -> ExitCode {
    let arguments: Vec<_> = env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let result = match arguments[..] {
        [] => run(),
        ["owner-invite"] => owner_invite(),
        ["owners"] => list_owners(),
        ["end-owner", id] => end_owner(id),
        ["reset-password", account] => reset_password(account),
        ["restore"] => list_backups(),
        ["restore", name] => restore(name),
        ["healthcheck"] => healthcheck(),
        ["--version"] => {
            println!("star-map-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let config = Config::read(&environment)?;
    let runtime = Runtime::new().map_err(|error| format!("The server can't start: {error}."))?;
    let result = runtime.block_on(run_until_stopped(config));
    // A backup may still be running. An unfinished one is cleaned up later.
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

async fn run_until_stopped(config: Config) -> Result<(), String> {
    // First of all, so that a stop during the start isn't missed.
    let stop = stop_signal()?;
    let _lock = Lock::take(&config.data)?;
    let mut database = Database::open(&config.data, unix_time())?;
    let listener = TcpListener::bind(config.listen)
        .await
        .map_err(|error| format!("The server can't listen on {}: {error}.", config.listen))?;
    println!(
        "Star Map community server {} for {}",
        env!("CARGO_PKG_VERSION"),
        config.public_url
    );
    if !database.has_owner().map_err(unreadable)? {
        let invite = database.owner_invite(unix_time()).map_err(unreadable)?;
        println!("This community has no owner yet.");
        print_owner_invite(&config.public_url, &invite);
    }
    if !config.portal {
        database.end_web_sessions().map_err(unreadable)?;
    }
    let data = config.data.clone();
    let app = Arc::new(App::new(config, database));
    let upkeep = tokio::spawn(upkeep(app.clone(), data));
    let reports = tokio::spawn(feedback::keep(app.clone()));
    let live = app.store().live().clone();
    let keeper = tokio::spawn(live.clone().keep());
    let stop = async move {
        stop.await;
        // These would never end by themselves.
        live.close();
    };
    serve::serve(listener, web::router(app), serve::CONNECTIONS, stop).await;
    upkeep.abort();
    keeper.abort();
    reports.abort();
    println!("The server has stopped.");
    Ok(())
}

/// Finishes when Docker, or a person at the keyboard, asks the server to stop.
fn stop_signal() -> Result<impl Future<Output = ()>, String> {
    let listen = |kind| signal(kind).map_err(|error| format!("The server can't start: {error}."));
    let mut terminate = listen(SignalKind::terminate())?;
    let mut interrupt = listen(SignalKind::interrupt())?;
    Ok(async move {
        select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// Make the daily backup and forget what has run out.
async fn upkeep(app: Arc<App>, data: std::path::PathBuf) {
    loop {
        app.tidy();
        let now = unix_time();
        // A failure has been logged, and there is another try in an hour.
        let empty = app
            .store()
            .run(move |database| {
                database.tidy(now)?;
                database.is_empty()
            })
            .await;
        // Before anyone has joined, a backup would only take up the day's turn.
        if empty == Ok(false) {
            let folder = data.clone();
            let backup = tokio::task::spawn_blocking(move || {
                store::back_up_daily(&folder, now).map_err(|error| error.to_string())
            });
            if let Ok(Err(error)) = backup.await {
                eprintln!("The daily backup failed: {error}. The next try is in an hour.");
            }
        }
        sleep(UPKEEP_EVERY).await;
    }
}

fn unreadable(_: Problem) -> String {
    "The server can't start, because its database doesn't work.".into()
}

fn print_owner_invite(public_url: &str, invite: &Invite) {
    println!(
        "Whoever opens this link, or pastes it in Star Map Companion, and signs in becomes an \
         owner. It works once, for 7 days, so keep it to yourself:\n{}",
        web::invite_link(public_url, invite)
    );
}

fn owner_invite() -> Result<(), String> {
    let public_url = config::public_url(&environment)?;
    let now = unix_time();
    let invite = Database::open(&config::data(&environment), now)?
        .owner_invite(now)
        .map_err(|_| "No invite could be made.")?;
    print_owner_invite(&public_url, &invite);
    Ok(())
}

fn list_owners() -> Result<(), String> {
    let database = Database::open(&config::data(&environment), unix_time())?;
    let owners = database.owners().map_err(|_| "The owners can't be read.")?;
    if owners.is_empty() {
        println!("There is no owner yet.");
    }
    for (id, name) in owners {
        println!("{id}  {name}");
    }
    Ok(())
}

fn end_owner(id: &str) -> Result<(), String> {
    let now = unix_time();
    Database::open(&config::data(&environment), now)?
        .end_owner(id, now)
        .map_err(|problem| match problem {
            Problem::NotFound => "There is no owner with this ID.",
            Problem::NotAllowed(reason) => reason,
            _ => "Nothing was changed.",
        })?;
    println!("They are a plain member now. The other owners can remove them in the app.");
    Ok(())
}

fn reset_password(account: &str) -> Result<(), String> {
    let public_url = config::public_url(&environment)?;
    if !config::private(&environment)? {
        return Err("PASSWORD_SIGN_IN is \"off\", so nobody can sign in with a password.".into());
    }
    let now = unix_time();
    let reset = Database::open(&config::data(&environment), now)?
        .make_any_reset(account, now)
        .map_err(|problem| match problem {
            Problem::NotFound => "There is no account with this ID or username.",
            Problem::NotAllowed(reason) => reason,
            _ => "No link could be made.",
        })?;
    println!(
        "Whoever opens this link can set a new password for the account, which signs it out \
         everywhere else. It works once, for 24 hours, and replaces any earlier one:\n{}",
        web::reset_link(&public_url, &reset)
    );
    Ok(())
}

fn list_backups() -> Result<(), String> {
    let names = store::backup_names(&config::data(&environment))
        .map_err(|error| format!("The backups can't be read: {error}."))?;
    if names.is_empty() {
        println!("There are no backups yet.");
    }
    for name in names {
        println!("{name}");
    }
    Ok(())
}

fn restore(name: &str) -> Result<(), String> {
    let folder = config::data(&environment);
    let _lock = Lock::take(&folder)?;
    let now = unix_time();
    let replaced = store::restore(&folder, name, now)?;
    // Brings it up to date and deletes again whoever has left since.
    Database::open(&folder, now)?;
    println!(
        "Restored {name}. {replaced} Everyone has to sign in again, and invites have to be made \
         again. You can start the server now."
    );
    Ok(())
}

/// For Docker, which has nothing else in the container to ask with.
fn healthcheck() -> Result<(), String> {
    let mut address = config::listen(&environment)?;
    if address.ip().is_unspecified() {
        let here: IpAddr = match address {
            SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        };
        address.set_ip(here);
    }
    let ask = || {
        let mut stream = TcpStream::connect_timeout(&address, HEALTH_TIMEOUT)?;
        stream.set_read_timeout(Some(HEALTH_TIMEOUT))?;
        stream.set_write_timeout(Some(HEALTH_TIMEOUT))?;
        stream.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
        let mut status = [0; 12];
        stream.read_exact(&mut status)?;
        Ok::<_, std::io::Error>(status)
    };
    match ask() {
        Ok(status) if status.ends_with(b" 200") => Ok(()),
        Ok(_) => Err("The server has a problem.".into()),
        Err(error) => Err(format!("The server doesn't answer: {error}.")),
    }
}
