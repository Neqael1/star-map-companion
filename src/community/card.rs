//! The card that a member of a party shows the others: the ship they fly and how
//! they are doing. Both are only ever what the player has chosen themselves.
//! Nothing of it comes from the game or the plan.
use std::time::UNIX_EPOCH;

use axum::http::Method;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use super::{
    ApiError, Community, SERVER_OUTDATED, Trouble, WHOLE, finish_or_trouble,
    hauls::{read_if_any, refuse},
    plain,
};

const NAME_LIMIT: usize = 80;
const SLUG_LIMIT: usize = 64;
const NOT_YET: &str = "The companion hasn't heard from the community yet. Try again in a moment.";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Ship {
    id: String,
    name: String,
}

impl Ship {
    fn checked(self) -> Option<Self> {
        let name = plain(&self.name, NAME_LIMIT);
        (is_slug(&self.id) && !name.is_empty()).then_some(Self { name, ..self })
    }
}

/// As the server gets it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NewCard {
    ship: Option<Ship>,
    state: Option<String>,
}

/// What the player has changed, as the page sends it. The rest stays as it is,
/// since they may have just changed that on another device.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Changes {
    /// What is left out isn't the same as none.
    #[serde(deserialize_with = "named")]
    ship: Option<Option<Ship>>,
    /// Such as "need-help". Which there are is up to the page.
    #[serde(deserialize_with = "named")]
    state: Option<Option<String>>,
}

fn named<'de, T: Deserialize<'de>, D: Deserializer<'de>>(field: D) -> Result<Option<T>, D::Error> {
    T::deserialize(field).map(Some)
}

impl Changes {
    /// `None` for what no server would take, or if nothing is changed.
    fn checked(self) -> Option<Self> {
        let ship = match self.ship {
            Some(Some(ship)) => Some(Some(ship.checked()?)),
            ship => ship,
        };
        let is_right = self.state.iter().flatten().all(|state| is_slug(state));
        let is_any = ship.is_some() || self.state.is_some();
        (is_right && is_any).then_some(Self { ship, ..self })
    }

    fn applied_to(self, card: Option<Card>) -> NewCard {
        let (ship, state) = card.map_or((None, None), |card| (card.ship, card.state));
        NewCard {
            ship: self.ship.unwrap_or(ship),
            state: self.state.unwrap_or(state),
        }
    }
}

/// As the server tells the party.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Card {
    ship: Option<Ship>,
    state: Option<String>,
    /// Since when `state` is like this, in Unix seconds.
    at: Option<u64>,
}

impl Card {
    /// What can't be used is left out, and `None` if nothing is left.
    fn checked(self) -> Option<Self> {
        let card = Self {
            ship: self.ship.and_then(Ship::checked),
            state: self.state.filter(|state| is_slug(state)),
            at: self.at.filter(|at| *at <= WHOLE),
        };
        (card.ship.is_some() || card.state.is_some()).then_some(card)
    }

    pub fn is_same(&self, other: &Self) -> bool {
        (&self.ship, &self.state) == (&other.ship, &other.state)
    }

    /// What the server makes of a new one, which it is about to say itself.
    fn after(before: Option<&Self>, card: NewCard, now: u64) -> Option<Self> {
        let same = before.filter(|before| before.state == card.state);
        let at = same.map_or(Some(now), |before| before.at);
        let NewCard { ship, state } = card;
        Self { ship, state, at }.checked()
    }
}

fn is_slug(text: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    (1..=SLUG_LIMIT).contains(&text.len()) && text.bytes().all(allowed)
}

/// One that makes no sense is no reason to do without the rest of the party.
pub fn read<'de, D: Deserializer<'de>>(card: D) -> Result<Option<Card>, D::Error> {
    let card = Value::deserialize(card)?;
    let card = serde_json::from_value::<Option<Card>>(card).ok().flatten();
    Ok(card.and_then(Card::checked))
}

impl Community {
    /// Change what this request names on the card that the party sees. Once this returns, the board has
    /// it too. As everywhere, that is finished even if the page is closed.
    pub async fn change_card(&self, request: &[u8]) -> Result<(), ApiError> {
        let changes = read_if_any::<Changes>(request)?.and_then(Changes::checked);
        let changes = changes.ok_or_else(|| {
            let message = "Choose a ship and a state from the lists.";
            refuse(Trouble::refused("bad_request", message))
        })?;
        let work = self.clone();
        let work = async move { work.show_card(changes).await };
        finish_or_trouble(work).await.map_err(refuse)
    }

    async fn show_card(&self, changes: Changes) -> Result<(), Trouble> {
        let unsupported = || Trouble::refused("unsupported", SERVER_OUTDATED);
        // One after the other, so that each starts from what the last one made.
        let _turn = self.0.live.card_turn.lock().await;
        let key = self.key_or_trouble().await?;
        if self.0.live.takes_cards(&key) == Some(false) {
            return Err(unsupported());
        }
        let me = self.signed_in_as().map(|(_, me)| me).unwrap_or_default();
        // Without knowing the rest of the card, it would be taken away.
        let before = self.0.live.own_card(&key, &me);
        let before = before.ok_or_else(|| Trouble::Unreachable(NOT_YET.into()))?;
        let card = changes.applied_to(before);
        let is_empty = card.ship.is_none() && card.state.is_none();
        let body = json!({ "card": (!is_empty).then_some(&card) });
        let path = "/v1/live/card";
        let answer = self.act_with(&key, Method::PUT, path, Some(&body)).await;
        answer.map_err(|trouble| match trouble.code() {
            "not_found" => unsupported(),
            _ => trouble,
        })?;
        let now = self.0.live.clock().duration_since(UNIX_EPOCH);
        let now = now.unwrap_or_default().as_secs();
        let after = |before: Option<&Card>| Card::after(before, card, now);
        self.0.live.change_card(&key, &me, after);
        Ok(())
    }
}
