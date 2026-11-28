//! Delivery of web inbox items into a realm (docs/02-rathena-integration.md §5.3).
//!
//! 1. [`start`]: conditional claim in Postgres (`pending → delivering`, new delivery id, lease).
//! 2. [`write`]: receipt + reward rows in one InnoDB transaction of the realm database.
//! 3. [`complete`]: `delivering → in_game` for the lease holder.
//!
//! [`reconcile`] handles expired leases with a tombstone, [`track`] follows deliveries in the game and recalls
//! uncollected RODEX mail before rAthena deletes it.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use midgard_rathena::delivery::{
    self, DeliveryError, ItemSpec, RecallOutcome, ReceiptState, RodexLimits, RodexMail,
    TombstoneOutcome, Tracked, WriteOutcome,
};
use midgard_rathena::probe::Capabilities;
use midgard_store::StoreError;
use midgard_store::escrow::{self, Claimed};
use sqlx::{MySqlPool, PgPool};
use uuid::Uuid;

pub const DEFAULT_LEASE: Duration = Duration::from_secs(120);
/// Rows per reconcile/track run.
pub const DEFAULT_BATCH: i64 = 500;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Delivery(#[from] DeliveryError),
    #[error("escrow item {0}: bad item data: {1}")]
    Item(Uuid, String),
}

/// What the orchestrator needs to know about one realm.
#[derive(Clone)]
pub struct Realm {
    pub id: String,
    pub write: MySqlPool,
    pub caps: Capabilities,
    /// `None` when RODEX is not used (unknown PACKETVER).
    pub rodex: Option<RodexLimits>,
    /// rAthena `mail_return_days` (0 = never deleted).
    pub mail_return_days: u32,
    /// Recall uncollected mail this long before rAthena would delete it.
    pub recall_margin: Duration,
    pub sender: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Rodex { char_id: u32 },
    Claim,
}

impl Target {
    fn name(self) -> &'static str {
        match self {
            Self::Rodex { .. } => "rodex",
            Self::Claim => "claim",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Written now, waiting in the game.
    InGame,
    /// The item is not pending (someone else claimed it, or it is not the caller's).
    NotPending,
    /// Nothing was written; the item is pending again. The reason is stored as its note.
    Refused(String),
    /// The write may or may not have committed (e.g. connection lost). The lease will run out and
    /// [`reconcile`] decides; the player sees "being delivered".
    Unclear(String),
}

/// Step 1.
pub async fn start(
    pg: &PgPool,
    escrow_id: Uuid,
    account_id: Uuid,
    realm: &Realm,
    game_account_id: u32,
    target: Target,
) -> Result<Option<Claimed>, Error> {
    let char_id = match target {
        Target::Rodex { char_id } => Some(char_id as i32),
        Target::Claim => None,
    };
    Ok(escrow::claim(
        pg,
        escrow_id,
        account_id,
        &realm.id,
        target.name(),
        game_account_id as i32,
        char_id,
        DEFAULT_LEASE,
    )
    .await?)
}

fn item_of(row_item: &serde_json::Value, id: Uuid) -> Result<ItemSpec, Error> {
    serde_json::from_value(row_item.clone()).map_err(|e| Error::Item(id, e.to_string()))
}

/// Step 2. Uses only what the claim fixed (realm, target, delivery id).
pub async fn write(
    realm: &Realm,
    escrow_id: Uuid,
    delivery_id: Uuid,
    game_account_id: u32,
    target: Target,
    item: &ItemSpec,
    title: &str,
) -> Result<WriteOutcome, DeliveryError> {
    let items = std::slice::from_ref(item);
    match target {
        Target::Rodex { char_id } => {
            let limits = realm.rodex.ok_or(DeliveryError::NotSupported(
                "RODEX needs packetver in the realm config",
            ))?;
            let body = format!(
                "Delivered by the web inbox. Ref {}",
                &delivery_id.simple().to_string()[..12]
            );
            let mail = RodexMail {
                sender: &realm.sender,
                title,
                body: &body,
                char_id,
                items,
            };
            delivery::deliver_rodex(
                &realm.write,
                &realm.caps,
                limits,
                delivery_id,
                escrow_id,
                game_account_id,
                &mail,
            )
            .await
        }
        Target::Claim => {
            delivery::deliver_claim(
                &realm.write,
                &realm.caps,
                delivery_id,
                escrow_id,
                game_account_id,
                title,
                items,
            )
            .await
        }
    }
}

/// Step 3.
pub async fn complete(pg: &PgPool, escrow_id: Uuid, claimed: &Claimed) -> Result<bool, Error> {
    Ok(escrow::finish(pg, escrow_id, claimed.lease_token).await?)
}

/// All three steps.
pub async fn deliver(
    pg: &PgPool,
    escrow_id: Uuid,
    account_id: Uuid,
    realm: &Realm,
    game_account_id: u32,
    target: Target,
    title: &str,
) -> Result<Outcome, Error> {
    let Some(row) = escrow::get(pg, escrow_id).await? else {
        return Ok(Outcome::NotPending);
    };
    let item = item_of(&row.item, escrow_id)?;
    let Some(claimed) = start(pg, escrow_id, account_id, realm, game_account_id, target).await?
    else {
        return Ok(Outcome::NotPending);
    };
    let result = write(
        realm,
        escrow_id,
        claimed.delivery_id,
        game_account_id,
        target,
        &item,
        title,
    )
    .await;
    match result {
        Ok(WriteOutcome::Written { .. }) | Ok(WriteOutcome::AlreadyExists(ReceiptState::Sent)) => {
            escrow::log_attempt(
                pg,
                escrow_id,
                claimed.delivery_id,
                &realm.id,
                "written",
                None,
            )
            .await?;
            complete(pg, escrow_id, &claimed).await?;
            Ok(Outcome::InGame)
        }
        Ok(WriteOutcome::AlreadyExists(state)) => {
            // A brand-new delivery id with a receipt can only mean a tombstone raced us; never write.
            let note = format!("receipt already {state:?}");
            escrow::log_attempt(
                pg,
                escrow_id,
                claimed.delivery_id,
                &realm.id,
                "duplicate_receipt",
                Some(&note),
            )
            .await?;
            Ok(Outcome::Unclear(note))
        }
        Err(
            e @ (DeliveryError::Invalid(_)
            | DeliveryError::NotSupported(_)
            | DeliveryError::WrongCharacter(_)
            | DeliveryError::InboxFull(_)),
        ) => {
            // These are detected before or inside a transaction that was rolled back: nothing was committed.
            let note = e.to_string();
            escrow::log_attempt(
                pg,
                escrow_id,
                claimed.delivery_id,
                &realm.id,
                "refused",
                Some(&note),
            )
            .await?;
            escrow::release(pg, escrow_id, claimed.delivery_id, &note).await?;
            Ok(Outcome::Refused(note))
        }
        Err(DeliveryError::Db(e)) => {
            let note = e.to_string();
            escrow::log_attempt(
                pg,
                escrow_id,
                claimed.delivery_id,
                &realm.id,
                "unclear",
                Some(&note),
            )
            .await?;
            Ok(Outcome::Unclear(note))
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    pub voided_and_released: usize,
    pub found_in_game: usize,
    pub settled: usize,
    /// Rows that failed (realm unreachable, lock timeout …); they are retried next run.
    pub errors: usize,
}

fn realm_ids(realms: &HashMap<String, Realm>) -> Vec<String> {
    realms.keys().cloned().collect()
}

/// Expired leases: tombstone the delivery id. Success means no worker can write it any more, so the item may go
/// back to `pending` (and later to another realm or character). A receipt means it was written.
/// One failing row never stops the others.
pub async fn reconcile(
    pg: &PgPool,
    realms: &HashMap<String, Realm>,
    batch: i64,
) -> Result<ReconcileReport, Error> {
    let mut report = ReconcileReport::default();
    for row in escrow::expired_leases(pg, &realm_ids(realms), batch).await? {
        let (Some(delivery_id), Some(realm)) = (
            row.delivery_id,
            row.realm_id.as_deref().and_then(|r| realms.get(r)),
        ) else {
            continue;
        };
        match reconcile_one(pg, realm, row.id, delivery_id).await {
            Ok(Reconciled::Released) => report.voided_and_released += 1,
            Ok(Reconciled::InGame) => report.found_in_game += 1,
            Ok(Reconciled::Settled) => report.settled += 1,
            Err(e) => {
                tracing::warn!(realm = %realm.id, %delivery_id, "reconcile failed, retrying later: {e}");
                report.errors += 1;
            }
        }
    }
    Ok(report)
}

enum Reconciled {
    Released,
    InGame,
    Settled,
}

async fn reconcile_one(
    pg: &PgPool,
    realm: &Realm,
    id: Uuid,
    delivery_id: Uuid,
) -> Result<Reconciled, Error> {
    let outcome = delivery::tombstone(&realm.write, delivery_id).await?;
    let result = match outcome {
        TombstoneOutcome::Voided
        | TombstoneOutcome::Exists(ReceiptState::Void | ReceiptState::Recalled) => {
            escrow::release(
                pg,
                id,
                delivery_id,
                "delivery abandoned; voided in the realm",
            )
            .await?;
            Reconciled::Released
        }
        TombstoneOutcome::Exists(ReceiptState::Sent) => {
            escrow::settle(pg, id, delivery_id, &["delivering"], "in_game").await?;
            Reconciled::InGame
        }
        TombstoneOutcome::Exists(ReceiptState::Received) => {
            escrow::settle(pg, id, delivery_id, &["delivering"], "received").await?;
            Reconciled::Settled
        }
    };
    escrow::log_attempt(
        pg,
        id,
        delivery_id,
        &realm.id,
        "reconciled",
        Some(&format!("{outcome:?}")),
    )
    .await?;
    Ok(result)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct TrackReport {
    pub received: usize,
    pub recalled: usize,
    pub waiting: usize,
    pub recipient_online: usize,
    /// Online recipients whose mail expires within the hour: rAthena will delete it; an operator should know.
    pub escalated: usize,
    pub needs_review: usize,
    pub errors: usize,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Follows up to `batch` `in_game` deliveries, least recently checked first. RODEX mail that would expire within the
/// realm's margin is recalled (only while the recipient is offline) and the item goes back to the web inbox.
/// One failing row never stops the others.
pub async fn track(
    pg: &PgPool,
    realms: &HashMap<String, Realm>,
    batch: i64,
) -> Result<TrackReport, Error> {
    let mut report = TrackReport::default();
    for row in escrow::in_game(pg, &realm_ids(realms), batch).await? {
        let (Some(delivery_id), Some(realm)) = (
            row.delivery_id,
            row.realm_id.as_deref().and_then(|r| realms.get(r)),
        ) else {
            continue;
        };
        escrow::touch(pg, row.id).await?;
        if let Err(e) = track_one(pg, realm, row.id, delivery_id, &mut report).await {
            tracing::warn!(realm = %realm.id, %delivery_id, "tracking failed, retrying later: {e}");
            report.errors += 1;
        }
    }
    Ok(report)
}

async fn track_one(
    pg: &PgPool,
    realm: &Realm,
    id: Uuid,
    delivery_id: Uuid,
    report: &mut TrackReport,
) -> Result<(), Error> {
    match delivery::track(&realm.write, delivery_id, realm.mail_return_days).await? {
        Tracked::Received | Tracked::Settled(ReceiptState::Received) => {
            delivery::mark_received(&realm.write, delivery_id).await?;
            escrow::settle(pg, id, delivery_id, &["in_game"], "received").await?;
            report.received += 1;
        }
        Tracked::InGame {
            sent_at: Some(sent),
        } if realm.mail_return_days > 0 => {
            let expiry = sent + i64::from(realm.mail_return_days) * 86_400;
            if now_unix() < expiry - realm.recall_margin.as_secs() as i64 {
                report.waiting += 1;
                return Ok(());
            }
            match recall_one(pg, realm, id, delivery_id).await? {
                RecallOutcome::Recalled => report.recalled += 1,
                RecallOutcome::AlreadyReceived => report.received += 1,
                RecallOutcome::RecipientOnline => {
                    report.recipient_online += 1;
                    if now_unix() >= expiry - 3_600 {
                        tracing::warn!(realm = %realm.id, %delivery_id, "recipient stays online; rAthena will delete the mail within the hour");
                        report.escalated += 1;
                    }
                }
                // The next run classifies the vanished mail.
                RecallOutcome::MailGone => report.waiting += 1,
                RecallOutcome::NotRecallable(_) => report.needs_review += 1,
            }
        }
        Tracked::InGame { .. } => report.waiting += 1,
        Tracked::Settled(ReceiptState::Recalled | ReceiptState::Void) => {
            escrow::release(pg, id, delivery_id, "recalled").await?;
            report.recalled += 1;
        }
        Tracked::MailGone {
            char_exists,
            past_expiry,
        } => {
            let note = if char_exists {
                "mail deleted by rAthena's expiry or collected and deleted; check the player's inventory"
            } else {
                "the character was deleted together with the mail"
            };
            tracing::warn!(realm = %realm.id, %delivery_id, past_expiry, "{note}");
            escrow::settle_with_note(
                pg,
                id,
                delivery_id,
                &["in_game"],
                "needs_review",
                Some(note),
            )
            .await?;
            report.needs_review += 1;
        }
        Tracked::Settled(ReceiptState::Sent) | Tracked::Unknown => {
            escrow::settle_with_note(
                pg,
                id,
                delivery_id,
                &["in_game"],
                "needs_review",
                Some("no receipt"),
            )
            .await?;
            report.needs_review += 1;
        }
    }
    Ok(())
}

/// Recalls one delivery (player wants another realm, or expiry is near).
pub async fn recall_one(
    pg: &PgPool,
    realm: &Realm,
    escrow_id: Uuid,
    delivery_id: Uuid,
) -> Result<RecallOutcome, Error> {
    let outcome = delivery::recall(&realm.write, delivery_id).await?;
    match outcome {
        RecallOutcome::Recalled => {
            escrow::release(pg, escrow_id, delivery_id, "recalled before expiry").await?;
        }
        RecallOutcome::AlreadyReceived => {
            escrow::settle(pg, escrow_id, delivery_id, &["in_game"], "received").await?;
        }
        RecallOutcome::RecipientOnline
        | RecallOutcome::NotRecallable(_)
        | RecallOutcome::MailGone => {}
    }
    escrow::log_attempt(
        pg,
        escrow_id,
        delivery_id,
        &realm.id,
        "recall",
        Some(&format!("{outcome:?}")),
    )
    .await?;
    Ok(outcome)
}
