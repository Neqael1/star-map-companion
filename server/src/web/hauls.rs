//! Hauls: what members post for others to fly. Only an app may post one, because
//! it takes a mission from a plan. A browser may do everything else.

use axum::body::Bytes;

use super::*;
use crate::store::{Board, Haul, NewHaul, Outcome, Progress};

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
        .route("/v1/hauls/{id}", get(haul))
        .route("/v1/hauls/{id}/close", put(close))
        .route(
            "/v1/hauls/{id}/parts/{part}/claim",
            post(claim).delete(free),
        )
        .route("/v1/hauls/{id}/parts/{part}/progress", put(progress))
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

/// What came with a request that may also come with nothing.
async fn body_if_any<T: DeserializeOwned + Default>(request: Request) -> Result<T, Problem> {
    let bytes = timeout(BODY_TIME, Bytes::from_request(request, &()))
        .await
        .map_err(|_| Problem::TooSlow)?
        .map_err(|_| NOT_UNDERSTOOD)?;
    if bytes.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(&bytes).map_err(|_| NOT_UNDERSTOOD)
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
