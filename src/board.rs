//! The status board: how the player and what they fly are doing, and what the
//! members of their party say about themselves.
//!
//! What the board shows is put together only when a page asks for it. A page that
//! says which revision it has is answered once there is another one. The player's
//! paired phone is shown the same as this computer.
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Query},
    http::{StatusCode, header},
    middleware,
    response::IntoResponse,
    routing::{get, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::watch,
    time::{Instant, sleep_until},
};

use crate::{
    ApiError,
    community::{BoardParty, Card, Community, Contact, refuse_other_sites},
    feedback::Side,
    telemetry::SHARED_TELEMETRY,
    telemetry_service::TelemetryService,
    vitals::Vitals,
};

/// The page takes the app for gone if it doesn't answer for a little longer.
const WAIT: Duration = Duration::from_secs(5);
/// Nobody tells that a party isn't shown any more because the connection to the
/// server has been gone for too long, so look now and then.
const LOOK_EVERY: Duration = Duration::from_secs(2);
const MAX_BODY_BYTES: usize = 4096;
const ONLY_ON_THE_COMPUTER: &str = "Sharing your live status can only be switched on in the app on your computer. You can switch it off here at any time.";

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Game {
    /// It says something about the player or a vehicle.
    Live,
    Waiting,
    /// The player hasn't connected it, or has paused that.
    Off,
}

#[derive(Serialize)]
struct Content<'a> {
    game: Game,
    me: Option<&'a Vitals>,
    /// Without a party, whether that is because there is none.
    community: Contact,
    party: Option<BoardParty>,
    /// What the player shows their party.
    card: Option<Card>,
    shared_telemetry: bool,
    /// Whether the party may see `me`. Only while that is possible at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    sharing: Option<bool>,
}

struct Shown {
    revision: u64,
    content: Value,
}

struct Shared {
    game: TelemetryService,
    community: Community,
    /// What was shown last, to anybody.
    last: Mutex<Shown>,
    /// Set when the app is quitting, so nothing keeps waiting.
    closed: watch::Sender<bool>,
}

#[derive(Clone)]
pub struct Board(Arc<Shared>);

impl Board {
    pub fn new(game: &TelemetryService, community: &Community) -> Self {
        // A page may still know a revision from before the app was started again.
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let last = Shown {
            revision: now.unwrap_or_default().as_millis() as u64,
            content: Value::Null,
        };
        Self(Arc::new(Shared {
            game: game.clone(),
            community: community.clone(),
            last: Mutex::new(last),
            closed: watch::Sender::new(false),
        }))
    }

    /// For both the desktop and the paired devices.
    pub fn routes<S: Clone + Send + Sync + 'static>(&self, side: Side) -> Router<S> {
        Router::new()
            .route("/api/board", get(read_board))
            .route("/api/board/card", put(change_card))
            .route("/api/board/sharing", put(change_sharing))
            .route("/api/hulls", get(read_hulls))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .layer(middleware::from_fn(refuse_other_sites))
            .layer(Extension(side))
            .layer(Extension(self.clone()))
    }

    /// Answer every waiting request now, so that quitting doesn't wait for them.
    pub fn close(&self) {
        self.0.closed.send_replace(true);
    }

    /// The board as it is now, with a new revision if it is another one.
    fn look(&self) -> (u64, Value) {
        // Held from here, or an older board could replace a newer one.
        let mut last = self.0.last.lock().unwrap_or_else(PoisonError::into_inner);
        let me = self.0.game.vitals().borrow().clone();
        let game = match (&me, self.0.game.is_wanted()) {
            (Some(_), _) => Game::Live,
            (None, true) => Game::Waiting,
            (None, false) => Game::Off,
        };
        let (community, mut party) = self.0.community.board_party();
        if let Some(party) = &mut party
            && let Some(me) = &me
        {
            party.know_better(me);
        }
        let card = party.as_ref().and_then(BoardParty::own_card);
        let content = json!(Content {
            game,
            me: me.as_deref(),
            community,
            party,
            card,
            shared_telemetry: SHARED_TELEMETRY,
            sharing: SHARED_TELEMETRY.then(|| self.0.community.shares_vitals()),
        });
        if last.content != content {
            last.revision += 1;
            last.content = content;
        }
        let mut answer = last.content.clone();
        answer["revision"] = last.revision.into();
        (last.revision, answer)
    }

    /// The board, once it is another one than that with the revision `after`.
    async fn read(&self, after: Option<u64>) -> Value {
        let until = Instant::now() + WAIT;
        // From before the first look, so that no change after it is missed.
        let mut vitals = self.0.game.vitals();
        let mut status = self.0.game.watch();
        let mut news = self.0.community.watch_party();
        let mut closed = self.0.closed.subscribe();
        loop {
            let is_over = *closed.borrow_and_update() || Instant::now() >= until;
            let (revision, board) = self.look();
            if is_over || after != Some(revision) {
                return board;
            }
            let look = until.min(Instant::now() + LOOK_EVERY);
            tokio::select! {
                () = told(&mut vitals) => {}
                () = told(&mut status) => {}
                () = told(&mut news) => {}
                () = told(&mut closed) => {}
                () = sleep_until(look) => {}
            }
        }
    }
}

async fn told<T>(source: &mut watch::Receiver<T>) {
    if source.changed().await.is_err() {
        // There will be nothing new.
        std::future::pending().await
    }
}

#[derive(Deserialize)]
struct BoardQuery {
    after: Option<u64>,
}

async fn read_board(
    Extension(board): Extension<Board>,
    Query(query): Query<BoardQuery>,
) -> Json<Value> {
    Json(board.read(query.after).await)
}

/// Answers with the board, which has the new card.
async fn change_card(
    Extension(board): Extension<Board>,
    card: Bytes,
) -> Result<Json<Value>, ApiError> {
    board.0.community.change_card(&card).await?;
    Ok(Json(board.look().1))
}

#[derive(Deserialize)]
struct SharingRequest {
    on: bool,
}

async fn change_sharing(
    Extension(board): Extension<Board>,
    Extension(side): Extension<Side>,
    Json(request): Json<SharingRequest>,
) -> Result<Json<Value>, ApiError> {
    // Whoever holds a paired phone isn't always the one whose computer it is.
    if SHARED_TELEMETRY && request.on && side == Side::Paired {
        let answer = json!({"error": ONLY_ON_THE_COMPUTER, "code": "only_on_computer"});
        return Err((StatusCode::UNPROCESSABLE_ENTITY, Json(answer)));
    }
    board.0.community.share_vitals(request.on).await?;
    Ok(Json(board.look().1))
}

async fn read_hulls() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json")],
        include_str!("../data/hulls.json"),
    )
}
