//! Everything that can go wrong with a request, as the app is told about it.

use axum::{
    Json,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Problem {
    UpdateRequired,
    ServerOutdated,
    InviteRequired,
    InviteInvalid,
    Blocked,
    CodeInvalid,
    UsernameTaken,
    PartTaken,
    HaulClosed,
    HaulChanged,
    OperationOver,
    OperationChanged,
    OperationOpen,
    SeatsTaken,
    NoSeat,
    OwnPart,
    PartyChanged,
    NoParty,
    WrongPassword,
    ResetInvalid,
    SignedOut,
    NotAllowed(&'static str),
    /// With the seconds to wait.
    RateLimited(u64),
    /// The same, saying what was too often.
    TooOften(&'static str, u64),
    NotFound,
    BadRequest(&'static str),
    /// Not a `BadRequest`, because the same request may well arrive next time.
    TooSlow,
    /// Nobody can share what the game says about them for now.
    SharingOff,
    /// Only feedback reports can't go anywhere. All else works.
    FeedbackUnavailable,
    Unavailable,
}

impl Problem {
    pub fn describe(self) -> (StatusCode, &'static str, &'static str) {
        match self {
            Self::UpdateRequired => (
                StatusCode::UPGRADE_REQUIRED,
                "update_required",
                "This community needs a newer Star Map Companion. Update the app and try again.",
            ),
            Self::ServerOutdated => (
                StatusCode::BAD_REQUEST,
                "server_outdated",
                "This community's server is too old for your app. Ask its owner to update it.",
            ),
            Self::InviteRequired => (
                StatusCode::FORBIDDEN,
                "invite_required",
                "You need an invite link to join this community.",
            ),
            Self::InviteInvalid => (
                StatusCode::FORBIDDEN,
                "invite_invalid",
                "This invite link doesn't work. Ask for a new one.",
            ),
            Self::Blocked => (
                StatusCode::FORBIDDEN,
                "blocked",
                "You were removed from this community, so you can't join it again.",
            ),
            Self::CodeInvalid => (
                StatusCode::BAD_REQUEST,
                "code_invalid",
                "This sign-in has expired. Start it again.",
            ),
            // The app shows this as it is, after it has given the sign-in up.
            Self::UsernameTaken => (
                StatusCode::CONFLICT,
                "username_taken",
                "Somebody in this community already has this username. Your invite wasn't used. \
                 Start again and choose another username.",
            ),
            Self::PartTaken => (
                StatusCode::CONFLICT,
                "part_taken",
                "Somebody else has this part of the haul now, or it was freed.",
            ),
            Self::HaulClosed => (
                StatusCode::CONFLICT,
                "haul_closed",
                "This haul is closed, so it can't be changed any more.",
            ),
            Self::HaulChanged => (
                StatusCode::CONFLICT,
                "haul_changed",
                "This haul has just been changed. Look at it again first.",
            ),
            Self::OperationOver => (
                StatusCode::CONFLICT,
                "operation_over",
                "This operation is over or cancelled, so it can't be changed any more.",
            ),
            Self::OperationChanged => (
                StatusCode::CONFLICT,
                "operation_changed",
                "This operation has just been changed. Look at it again first.",
            ),
            Self::OperationOpen => (StatusCode::CONFLICT, "operation_open", "Cancel it first."),
            Self::SeatsTaken => (
                StatusCode::CONFLICT,
                "seats_taken",
                "More are in this crew than that. Somebody has to leave it first.",
            ),
            Self::NoSeat => (
                StatusCode::CONFLICT,
                "no_seat",
                "There is no open seat in this crew.",
            ),
            Self::OwnPart => (
                StatusCode::CONFLICT,
                "own_part",
                "This is your own part, so you can't take a seat in its crew.",
            ),
            Self::PartyChanged => (
                StatusCode::CONFLICT,
                "party_changed",
                "This haul's party has just changed. Look again first.",
            ),
            Self::NoParty => (StatusCode::CONFLICT, "no_party", "You aren't in a party."),
            // The same whether or not there is such a username.
            Self::WrongPassword => (
                StatusCode::FORBIDDEN,
                "wrong_password",
                "This username and password don't belong together. Check both and try again.",
            ),
            Self::ResetInvalid => (
                StatusCode::FORBIDDEN,
                "reset_invalid",
                "This link doesn't work any more. Ask an owner of the community for a new one.",
            ),
            Self::SignedOut => (
                StatusCode::UNAUTHORIZED,
                "signed_out",
                "You are signed out. Sign in again.",
            ),
            Self::NotAllowed(message) => (StatusCode::FORBIDDEN, "not_allowed", message),
            Self::RateLimited(120..) => (
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "You have done as much as your rank may in one day. Try again later, or ask an owner.",
            ),
            Self::RateLimited(_) => (
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "That was too often. Wait a moment and try again.",
            ),
            Self::TooOften(message, _) => (StatusCode::TOO_MANY_REQUESTS, "rate_limited", message),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "not_found",
                "There is nothing like that here.",
            ),
            Self::BadRequest(message) => (StatusCode::BAD_REQUEST, "bad_request", message),
            Self::TooSlow => (
                StatusCode::REQUEST_TIMEOUT,
                "too_slow",
                "The rest of this request didn't arrive in time. Try again.",
            ),
            // Apps that know nothing of this say that their party doesn't see it
            // yet, and try again.
            Self::SharingOff => (
                StatusCode::FORBIDDEN,
                "sharing_off",
                "Sharing what the game says about you is switched off for now, until RSI confirms \
                 that players may share game telemetry with each other.",
            ),
            Self::FeedbackUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "feedback_unavailable",
                "Reports can't be passed on at the moment. Try again later, or save this one as a \
                 file.",
            ),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "The community server has a problem. Try again later.",
            ),
        }
    }

    /// Finish an answer that has the right status and body.
    pub fn answer(self, body: impl IntoResponse) -> Response {
        let mut response = (self.describe().0, body).into_response();
        let wait = match self {
            Self::RateLimited(seconds) | Self::TooOften(_, seconds) => Some(seconds),
            // It takes an update of the server to change that.
            Self::SharingOff => Some(60 * 60),
            _ => None,
        };
        if let Some(seconds) = wait {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, seconds.into());
        }
        response
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let (_, code, message) = self.describe();
        self.answer(Json(
            serde_json::json!({ "error": code, "message": message }),
        ))
    }
}

/// SQLite's messages name tables and columns but never what is in them.
impl From<rusqlite::Error> for Problem {
    fn from(error: rusqlite::Error) -> Self {
        eprintln!("The database could not do its work: {error}");
        Self::Unavailable
    }
}
