//! Feedback reports, which only an app can send.

use tokio::time::Instant as Clock;

use super::*;
use crate::feedback::{self, NewFeedback};

pub const PATH: &str = "/v1/feedback";
/// A picture of 1 MB, which takes up a third more on its way, and the rest.
const SIZE_LIMIT: usize = 2 * 1024 * 1024;
/// For that much over a slow connection. The rest of the time is GitHub's.
const SENDING_TIME: Duration = Duration::from_secs(15);
/// For the whole request. What happens in it has a shorter time of its own, and
/// tells more about what went wrong.
pub const REQUEST_TIME: Duration = feedback::PATIENCE.saturating_add(Duration::from_secs(5));

pub fn routes() -> Router<Arc<App>> {
    let sending = post(send).layer(DefaultBodyLimit::max(SIZE_LIMIT));
    Router::new().route(PATH, sending)
}

async fn send(
    State(app): State<Arc<App>>,
    caller: Caller,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let started = Clock::now();
    let web = matches!(caller, Caller::Web(_));
    let by = app
        .signed_in(caller, move |_, account, _| {
            if web {
                return Err(Problem::NotAllowed(
                    "Reports can only be sent from Star Map Companion, not from the browser.",
                ));
            }
            Ok(account.id)
        })
        .await?;
    let place = app.feedback().ok_or(Problem::NotFound)?.enter(&by)?;
    let new: NewFeedback = body_within(request, SENDING_TIME).await?;
    let new = new.checked()?;
    let id = new.0.id.clone();
    let is_new = feedback::pass_on(app, by, new, place, started).await?;
    let status = if is_new {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(json!({ "id": id }))))
}
