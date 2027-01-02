//! Hauls: what members post for others to fly. Only an app may post one, because
//! it takes a mission from a plan. A browser may do everything else.

use super::*;
use crate::store::{Board, FreeParts, Haul, NewHaul, Outcome, Progress};

/// Fifty parts with all their stops. Everything else is far smaller.
const HAUL_LIMIT: usize = 128 * 1024;
/// For that much over a slow connection.
const HAUL_TIME: Duration = Duration::from_secs(15);

const NOT_FOR_BROWSERS: Problem =
    Problem::NotAllowed("Hauls can only be posted in Star Map Companion, not in the browser.");

pub fn routes() -> Router<Arc<App>> {
    let posting = post(post_haul).layer(DefaultBodyLimit::max(HAUL_LIMIT));
    Router::new()
        .route("/v1/hauls", posting.get(hauls))
        .route("/v1/hauls/free-parts", get(free_parts))
        .route("/v1/hauls/{id}", get(haul))
        .route("/v1/hauls/{id}/close", put(close))
        .route(
            "/v1/hauls/{id}/parts/{part}/claim",
            post(claim).delete(free),
        )
        .route("/v1/hauls/{id}/parts/{part}/progress", put(progress))
        .route("/v1/hauls/{id}/parts/{part}/seats", put(seats))
        .route("/v1/hauls/{id}/parts/{part}/crew", put(join))
        .route("/v1/hauls/{id}/parts/{part}/crew/{account}", delete(leave))
}

/// Do `work` for whoever is signed in. The database is told who asks and what
/// time it is.
async fn change<T: Send + 'static>(
    app: &App,
    caller: Caller,
    work: impl FnOnce(&mut Database, &str, u64) -> Result<T, Problem> + Send + 'static,
) -> Result<T, Problem> {
    let now = app.now();
    app.signed_in(caller, move |database, account, _| {
        work(database, &account.id, now)
    })
    .await
}

/// Whether anybody is signed in, before waiting for the rest of a request.
async fn may_change(app: &App, caller: Caller) -> Result<(), Problem> {
    change(app, caller, |_, _, _| Ok(())).await
}

async fn hauls(State(app): State<Arc<App>>, caller: Caller) -> Result<Json<Board>, Problem> {
    app.signed_in(caller, |database, account, _| database.hauls(&account.id))
        .await
        .map(Json)
}

async fn free_parts(
    State(app): State<Arc<App>>,
    caller: Caller,
) -> Result<Json<FreeParts>, Problem> {
    app.signed_in(caller, |database, account, _| {
        database.free_parts(&account.id)
    })
    .await
    .map(Json)
}

async fn haul(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<Json<Haul>, Problem> {
    app.signed_in(caller, move |database, account, _| {
        database.haul(&account.id, &id)
    })
    .await
    .map(Json)
}

async fn post_haul(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<(StatusCode, Json<Haul>), Problem> {
    may_change(&app, caller).await?;
    if matches!(caller, Caller::Web(_)) {
        return Err(NOT_FOR_BROWSERS);
    }
    let new: NewHaul = body_within(request, HAUL_TIME).await?;
    let (haul, is_new) = change(&app, caller, |database, by, now| {
        database.post_haul(by, new, now)
    })
    .await?;
    let status = if is_new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(haul)))
}

#[derive(Deserialize)]
struct Closing {
    outcome: Outcome,
}

async fn close(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<Json<Haul>, Problem> {
    may_change(&app, caller).await?;
    let Closing { outcome } = body(request).await?;
    change(&app, caller, move |database, by, now| {
        database.close_haul(by, &id, outcome, now)
    })
    .await
    .map(Json)
}

/// The IDs of a haul and of one of its parts in an address.
struct PartOf(String, String);

impl<S: Send + Sync> FromRequestParts<S> for PartOf {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        let ids = Path::from_request_parts(parts, state).await;
        ids.map(|Path((haul, part))| Self(haul, part))
            .map_err(|_| Problem::NotFound)
    }
}

async fn claim(
    State(app): State<Arc<App>>,
    caller: Caller,
    PartOf(id, part): PartOf,
) -> Result<Json<Haul>, Problem> {
    change(&app, caller, move |database, by, now| {
        database.claim_part(by, &id, &part, now)
    })
    .await
    .map(Json)
}

#[derive(Default, Deserialize)]
struct Freeing {
    claim: Option<String>,
    version: Option<u64>,
}

async fn free(
    State(app): State<Arc<App>>,
    caller: Caller,
    PartOf(id, part): PartOf,
    request: Request,
) -> Result<Json<Haul>, Problem> {
    may_change(&app, caller).await?;
    let Freeing { claim, version } = body_if_any(request).await?;
    change(&app, caller, move |database, by, now| {
        database.free_part(by, &id, &part, claim.as_deref(), version, now)
    })
    .await
    .map(Json)
}

async fn progress(
    State(app): State<Arc<App>>,
    caller: Caller,
    PartOf(id, part): PartOf,
    request: Request,
) -> Result<Json<Haul>, Problem> {
    may_change(&app, caller).await?;
    let progress: Progress = body(request).await?;
    change(&app, caller, move |database, by, now| {
        database.set_progress(by, &id, &part, &progress, now)
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct Seats {
    claim: String,
    seats: u32,
}

async fn seats(
    State(app): State<Arc<App>>,
    caller: Caller,
    PartOf(id, part): PartOf,
    request: Request,
) -> Result<Json<Haul>, Problem> {
    may_change(&app, caller).await?;
    let Seats { claim, seats } = body(request).await?;
    change(&app, caller, move |database, by, now| {
        database.set_seats(by, &id, &part, &claim, seats, now)
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct Joining {
    role: String,
    /// Whom the player saw as the holder.
    holder: String,
}

async fn join(
    State(app): State<Arc<App>>,
    caller: Caller,
    PartOf(id, part): PartOf,
    request: Request,
) -> Result<Json<Haul>, Problem> {
    may_change(&app, caller).await?;
    let Joining { role, holder } = body(request).await?;
    change(&app, caller, move |database, by, now| {
        database.join_crew(by, &id, &part, &role, &holder, now)
    })
    .await
    .map(Json)
}

#[derive(Default, Deserialize)]
struct Leaving {
    claim: Option<String>,
}

/// The IDs of a haul, of one of its parts and of an account in an address.
struct MateOf(String, String, String);

impl<S: Send + Sync> FromRequestParts<S> for MateOf {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        let ids = Path::from_request_parts(parts, state).await;
        ids.map(|Path((haul, part, account))| Self(haul, part, account))
            .map_err(|_| Problem::NotFound)
    }
}

async fn leave(
    State(app): State<Arc<App>>,
    caller: Caller,
    MateOf(id, part, account): MateOf,
    request: Request,
) -> Result<Json<Haul>, Problem> {
    may_change(&app, caller).await?;
    let Leaving { claim } = body_if_any(request).await?;
    change(&app, caller, move |database, by, now| {
        database.leave_crew(by, &id, &part, &account, claim.as_deref(), now)
    })
    .await
    .map(Json)
}
