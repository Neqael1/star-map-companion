//! Operations: events that members sign up for. The app and the page for
//! browsers may do the same.

use super::*;
use crate::store::{Edit, NewOperation, Operation, OperationList, Signup};

/// A description and twelve roles are far smaller.
const OPERATION_LIMIT: usize = 64 * 1024;

pub fn routes() -> Router<Arc<App>> {
    let limit = || DefaultBodyLimit::max(OPERATION_LIMIT);
    Router::new()
        .route(
            "/v1/operations",
            post(create).layer(limit()).get(operations),
        )
        .route(
            "/v1/operations/{id}",
            put(edit)
                .layer(limit())
                .get(operation)
                .delete(delete_operation),
        )
        .route("/v1/operations/{id}/cancel", put(cancel))
        .route("/v1/operations/{id}/signup", put(sign_up).delete(take_back))
        .route("/v1/operations/{id}/signups/{account}", delete(remove))
}

/// Do `work` for whoever is signed in. The database is told who asks and what
/// time it is.
async fn with<T: Send + 'static>(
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
    with(app, caller, |_, _, _| Ok(())).await
}

async fn operations(
    State(app): State<Arc<App>>,
    caller: Caller,
) -> Result<Json<OperationList>, Problem> {
    with(&app, caller, |database, by, now| {
        database.operations(by, now)
    })
    .await
    .map(Json)
}

async fn operation(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<Json<Operation>, Problem> {
    with(&app, caller, move |database, by, now| {
        database.operation(by, &id, now)
    })
    .await
    .map(Json)
}

async fn create(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<(StatusCode, Json<Operation>), Problem> {
    may_change(&app, caller).await?;
    let new: NewOperation = body(request).await?;
    let (operation, is_new) = with(&app, caller, |database, by, now| {
        database.create_operation(by, new, now)
    })
    .await?;
    let status = if is_new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(operation)))
}

async fn edit(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<Json<Operation>, Problem> {
    may_change(&app, caller).await?;
    let edit: Edit = body(request).await?;
    with(&app, caller, move |database, by, now| {
        database.edit_operation(by, &id, edit, now)
    })
    .await
    .map(Json)
}

async fn cancel(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<Json<Operation>, Problem> {
    with(&app, caller, move |database, by, now| {
        database.cancel_operation(by, &id, now)
    })
    .await
    .map(Json)
}

async fn delete_operation(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<StatusCode, Problem> {
    with(&app, caller, move |database, by, now| {
        database.delete_operation(by, &id, now)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn sign_up(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
    request: Request,
) -> Result<Json<Operation>, Problem> {
    may_change(&app, caller).await?;
    let signup: Signup = body(request).await?;
    with(&app, caller, move |database, by, now| {
        database.sign_up(by, &id, signup, now)
    })
    .await
    .map(Json)
}

async fn take_back(
    State(app): State<Arc<App>>,
    caller: Caller,
    Id(id): Id,
) -> Result<Json<Operation>, Problem> {
    with(&app, caller, move |database, by, now| {
        database.remove_signup(by, &id, by, now)
    })
    .await
    .map(Json)
}

/// The IDs of an operation and of an account in an address.
struct SignupOf(String, String);

impl<S: Send + Sync> FromRequestParts<S> for SignupOf {
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        let ids = Path::from_request_parts(parts, state).await;
        ids.map(|Path((operation, account))| Self(operation, account))
            .map_err(|_| Problem::NotFound)
    }
}

async fn remove(
    State(app): State<Arc<App>>,
    caller: Caller,
    SignupOf(id, account): SignupOf,
) -> Result<Json<Operation>, Problem> {
    with(&app, caller, move |database, by, now| {
        database.remove_signup(by, &id, &account, now)
    })
    .await
    .map(Json)
}
