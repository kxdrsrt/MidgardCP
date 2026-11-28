//! Writes that bring web rewards into the game (docs/02-rathena-integration.md §5).
//!
//! Every delivery writes its receipt row in `midgardcp_receipt` **first**, inside the same InnoDB transaction as the
//! reward rows. A delivery id that already has a receipt (`sent`, `received`, `recalled` or the tombstone `void`)
//! is never written again, so a delayed or repeated worker cannot deliver twice.

use serde::{Deserialize, Serialize};
use sqlx::{MySqlPool, Row};
use uuid::Uuid;

use crate::probe::Capabilities;

/// rAthena limits (`src/common/mmo.hpp`): `NAME_LENGTH` 24, `MAIL_TITLE_LENGTH` 40, `MAIL_MAX_INBOX` 30; the
/// strings are NUL-terminated C arrays, so one byte less is usable.
pub const MAX_NAME_BYTES: usize = 23;
pub const MAX_TITLE_BYTES: usize = 39;
pub const MAIL_MAX_INBOX: i64 = 30;
/// Mails kept free in the in-game inbox so players can still receive mail from other players.
pub const INBOX_RESERVE: i64 = 5;
/// `MAX_AMOUNT` (mmo.hpp): larger stacks are dropped by the map-server after the char-server already deleted the
/// attachment, and `struct item.amount` is 16 bit.
pub const MAX_AMOUNT: u32 = 30_000;
/// Safety margin around rAthena's mail expiry when deciding whether a vanished mail could have expired.
const EXPIRY_MARGIN_SECS: i64 = 3_600;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RandomOption {
    pub id: i16,
    pub value: i16,
    pub param: i8,
}

/// One item stack as rAthena stores it. `unique_id` is always 0: the map-server assigns it on load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemSpec {
    pub nameid: u32,
    pub amount: u32,
    #[serde(default)]
    pub refine: u8,
    #[serde(default = "yes")]
    pub identify: bool,
    #[serde(default)]
    pub cards: [u32; 4],
    #[serde(default)]
    pub bound: u8,
    #[serde(default)]
    pub options: Vec<RandomOption>,
    #[serde(default)]
    pub enchantgrade: u8,
}

fn yes() -> bool {
    true
}

impl ItemSpec {
    pub fn simple(nameid: u32, amount: u32) -> Self {
        Self {
            nameid,
            amount,
            refine: 0,
            identify: true,
            cards: [0; 4],
            bound: 0,
            options: Vec::new(),
            enchantgrade: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiptState {
    Sent,
    Received,
    Recalled,
    Void,
}

impl ReceiptState {
    fn parse(s: &str) -> Result<Self, DeliveryError> {
        Ok(match s {
            "sent" => Self::Sent,
            "received" => Self::Received,
            "recalled" => Self::Recalled,
            "void" => Self::Void,
            other => {
                return Err(DeliveryError::Invalid(format!(
                    "unknown receipt state {other:?}"
                )));
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome {
    /// Written now. `mail_id` for RODEX.
    Written { mail_id: Option<u64> },
    /// The delivery id has a receipt already; nothing was written.
    AlreadyExists(ReceiptState),
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error("delivery: {0}")]
    Invalid(String),
    #[error("delivery: realm cannot do this: {0}")]
    NotSupported(&'static str),
    #[error("delivery: character {0} does not exist or does not belong to the account")]
    WrongCharacter(u32),
    #[error("delivery: the in-game mailbox is full ({0} mails)")]
    InboxFull(i64),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

#[derive(Debug, Clone, Copy)]
pub struct RodexLimits {
    pub attachments: usize,
    pub body_bytes: usize,
}

impl RodexLimits {
    pub fn for_packetver(packetver: u32) -> Self {
        let (attachments, body) = crate::probe::rodex_limits(packetver);
        Self {
            attachments,
            body_bytes: body - 1,
        }
    }
}

pub struct RodexMail<'a> {
    pub sender: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub char_id: u32,
    pub items: &'a [ItemSpec],
}

fn check_len(what: &str, s: &str, max: usize) -> Result<(), DeliveryError> {
    if s.len() > max {
        return Err(DeliveryError::Invalid(format!(
            "{what} is {} bytes, rAthena allows {max}",
            s.len()
        )));
    }
    Ok(())
}

fn check_item(it: &ItemSpec) -> Result<(), DeliveryError> {
    if it.nameid == 0 || it.amount == 0 || it.amount > MAX_AMOUNT {
        return Err(DeliveryError::Invalid(format!(
            "item {} x{}: amount must be 1..={MAX_AMOUNT}",
            it.nameid, it.amount
        )));
    }
    Ok(())
}

fn is_duplicate(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.is_unique_violation())
}

async fn receipt_state(
    conn: &mut sqlx::MySqlConnection,
    delivery_id: Uuid,
) -> Result<ReceiptState, DeliveryError> {
    let s: String = sqlx::query_scalar(
        "SELECT CAST(`state` AS CHAR) FROM `midgardcp_receipt` WHERE `delivery_id` = ?",
    )
    .bind(delivery_id)
    .fetch_one(&mut *conn)
    .await?;
    ReceiptState::parse(&s)
}

/// Inserts the receipt; `Some(state)` if the delivery id exists already.
async fn insert_receipt(
    conn: &mut sqlx::MySqlConnection,
    delivery_id: Uuid,
    escrow_item_id: Option<Uuid>,
    account_id: u32,
    char_id: u32,
    state: &str,
) -> Result<Option<ReceiptState>, DeliveryError> {
    let res = sqlx::query(
        "INSERT INTO `midgardcp_receipt` (`delivery_id`, `escrow_item_id`, `account_id`, `char_id`, `state`) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(delivery_id)
    .bind(escrow_item_id)
    .bind(account_id)
    .bind(char_id)
    .bind(state)
    .execute(&mut *conn)
    .await;
    match res {
        Ok(_) => Ok(None),
        Err(e) if is_duplicate(&e) => Ok(Some(receipt_state(conn, delivery_id).await?)),
        Err(e) => Err(e.into()),
    }
}

/// RODEX: receipt, then one mail with its attachments, in one transaction.
pub async fn deliver_rodex(
    pool: &MySqlPool,
    caps: &Capabilities,
    limits: RodexLimits,
    delivery_id: Uuid,
    escrow_item_id: Uuid,
    account_id: u32,
    mail: &RodexMail<'_>,
) -> Result<WriteOutcome, DeliveryError> {
    if !caps.rodex || !caps.receipt {
        return Err(DeliveryError::NotSupported(
            "RODEX tables and midgardcp_receipt (InnoDB) are required",
        ));
    }
    check_len("sender", mail.sender, MAX_NAME_BYTES)?;
    check_len("title", mail.title, MAX_TITLE_BYTES)?;
    check_len("message", mail.body, limits.body_bytes)?;
    if mail.items.is_empty() || mail.items.len() > limits.attachments {
        return Err(DeliveryError::Invalid(format!(
            "{} items; this server takes 1 to {} attachments per mail",
            mail.items.len(),
            limits.attachments
        )));
    }
    for it in mail.items {
        check_item(it)?;
        if it.options.len() > 5 {
            return Err(DeliveryError::Invalid(format!(
                "more than 5 random options: {it:?}"
            )));
        }
    }

    let mut tx = pool.begin().await?;
    if let Some(state) = insert_receipt(
        &mut tx,
        delivery_id,
        Some(escrow_item_id),
        account_id,
        mail.char_id,
        "sent",
    )
    .await?
    {
        tx.rollback().await?;
        return Ok(WriteOutcome::AlreadyExists(state));
    }

    let owner =
        sqlx::query("SELECT `account_id`, CAST(`name` AS CHAR) FROM `char` WHERE `char_id` = ?")
            .bind(mail.char_id)
            .fetch_optional(&mut *tx)
            .await?;
    let dest_name: String = match owner {
        Some(row) if row.try_get::<u32, _>(0)? == account_id => row.try_get(1)?,
        _ => {
            tx.rollback().await?;
            return Err(DeliveryError::WrongCharacter(mail.char_id));
        }
    };

    let inbox: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM `mail` WHERE `dest_id` = ? AND `status` < 3")
            .bind(mail.char_id)
            .fetch_one(&mut *tx)
            .await?;
    if inbox + 1 > MAIL_MAX_INBOX - INBOX_RESERVE {
        tx.rollback().await?;
        return Err(DeliveryError::InboxFull(inbox));
    }

    // type 0 = normal mail, status 0 = new (mmo.hpp); send_id 0 = from the server.
    let mail_id = sqlx::query(
        "INSERT INTO `mail` (`send_name`, `send_id`, `dest_name`, `dest_id`, `title`, `message`, `time`, `status`, \
         `zeny`, `type`) VALUES (?, 0, ?, ?, ?, ?, UNIX_TIMESTAMP(), 0, 0, 0)",
    )
    .bind(mail.sender)
    .bind(&dest_name)
    .bind(mail.char_id)
    .bind(mail.title)
    .bind(mail.body)
    .execute(&mut *tx)
    .await?
    .last_insert_id();

    for (index, it) in mail.items.iter().enumerate() {
        let mut cols = String::from(
            "`id`, `index`, `nameid`, `amount`, `refine`, `attribute`, `identify`, `card0`, `card1`, `card2`, \
             `card3`, `unique_id`, `bound`",
        );
        let mut marks = String::from("?, ?, ?, ?, ?, 0, ?, ?, ?, ?, ?, 0, ?");
        if caps.enchantgrade {
            cols.push_str(", `enchantgrade`");
            marks.push_str(", ?");
        }
        if caps.random_options {
            for i in 0..5 {
                cols.push_str(&format!(
                    ", `option_id{i}`, `option_val{i}`, `option_parm{i}`"
                ));
                marks.push_str(", ?, ?, ?");
            }
        } else if !it.options.is_empty() {
            tx.rollback().await?;
            return Err(DeliveryError::NotSupported("random options"));
        }
        let sql = format!("INSERT INTO `mail_attachments` ({cols}) VALUES ({marks})");
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(mail_id)
            .bind(index as u16)
            .bind(it.nameid)
            .bind(it.amount)
            .bind(it.refine)
            .bind(i16::from(it.identify))
            .bind(it.cards[0])
            .bind(it.cards[1])
            .bind(it.cards[2])
            .bind(it.cards[3])
            .bind(it.bound);
        if caps.enchantgrade {
            q = q.bind(it.enchantgrade);
        }
        if caps.random_options {
            for i in 0..5 {
                let o = it.options.get(i).cloned().unwrap_or_default();
                q = q.bind(o.id).bind(o.value).bind(o.param);
            }
        }
        q.execute(&mut *tx).await?;
    }

    sqlx::query("UPDATE `midgardcp_receipt` SET `mail_id` = ? WHERE `delivery_id` = ?")
        .bind(mail_id)
        .bind(delivery_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(WriteOutcome::Written {
        mail_id: Some(mail_id),
    })
}

/// Courier NPC path: receipt plus one `midgardcp_claim` row per item, in one transaction.
pub async fn deliver_claim(
    pool: &MySqlPool,
    caps: &Capabilities,
    delivery_id: Uuid,
    escrow_item_id: Uuid,
    account_id: u32,
    title: &str,
    items: &[ItemSpec],
) -> Result<WriteOutcome, DeliveryError> {
    if !caps.claim || !caps.receipt {
        return Err(DeliveryError::NotSupported(
            "midgardcp_claim and midgardcp_receipt (InnoDB) are required",
        ));
    }
    check_len("title", title, 60)?;
    if items.is_empty() || items.iter().any(|it| !it.options.is_empty()) {
        return Err(DeliveryError::Invalid(
            "claims carry 1 or more items without random options".into(),
        ));
    }
    for it in items {
        check_item(it)?;
    }
    let mut tx = pool.begin().await?;
    if let Some(state) = insert_receipt(
        &mut tx,
        delivery_id,
        Some(escrow_item_id),
        account_id,
        0,
        "sent",
    )
    .await?
    {
        tx.rollback().await?;
        return Ok(WriteOutcome::AlreadyExists(state));
    }
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM `login` WHERE `account_id` = ?)")
            .bind(account_id)
            .fetch_one(&mut *tx)
            .await?;
    if !exists {
        tx.rollback().await?;
        return Err(DeliveryError::Invalid(format!(
            "game account {account_id} does not exist"
        )));
    }
    for it in items {
        sqlx::query(
            "INSERT INTO `midgardcp_claim` (`delivery_id`, `account_id`, `kind`, `nameid`, `amount`, `refine`, \
             `identify`, `card0`, `card1`, `card2`, `card3`, `bound`, `title`) \
             VALUES (?, ?, 'item', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(delivery_id)
        .bind(account_id)
        .bind(it.nameid)
        .bind(it.amount)
        .bind(it.refine)
        .bind(u8::from(it.identify))
        .bind(it.cards[0])
        .bind(it.cards[1])
        .bind(it.cards[2])
        .bind(it.cards[3])
        .bind(it.bound)
        .bind(title)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(WriteOutcome::Written { mail_id: None })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TombstoneOutcome {
    /// The id is now void: no worker can ever write it.
    Voided,
    /// A receipt existed: the delivery happened (or was settled) before.
    Exists(ReceiptState),
}

/// Fencing for abandoned deliveries (docs/02 §5.3 step 4).
pub async fn tombstone(
    pool: &MySqlPool,
    delivery_id: Uuid,
) -> Result<TombstoneOutcome, DeliveryError> {
    let mut conn = pool.acquire().await?;
    Ok(
        match insert_receipt(&mut conn, delivery_id, None, 0, 0, "void").await? {
            None => TombstoneOutcome::Voided,
            Some(state) => TombstoneOutcome::Exists(state),
        },
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tracked {
    /// Waiting in the game; `sent_at` is the mail time (Unix seconds) for RODEX.
    InGame { sent_at: Option<i64> },
    /// Collected: the mail is still there without attachments, or it is gone before it could have expired (players
    /// cannot delete mail that still has attachments, `clif_parse_Mail_delete`), or every claim row is claimed.
    Received,
    /// The mail is gone and that does not prove collection: rAthena's expiry may have deleted it together with the
    /// items, or the character was deleted. Needs a person.
    MailGone {
        char_exists: bool,
        past_expiry: bool,
    },
    /// Recalled, voided or marked received before.
    Settled(ReceiptState),
    /// No receipt for this id.
    Unknown,
}

/// `mail_return_days` is the realm's rAthena setting (0 = server mail is never deleted).
pub async fn track(
    pool: &MySqlPool,
    delivery_id: Uuid,
    mail_return_days: u32,
) -> Result<Tracked, DeliveryError> {
    // Expiry is computed on the database clock, the same clock rAthena's expiry query uses.
    let row = sqlx::query(
        "SELECT CAST(`state` AS CHAR), `mail_id`, `char_id`, \
         CAST(? > 0 AND UNIX_TIMESTAMP(`created_at`) + ? * 86400 - ? <= UNIX_TIMESTAMP() AS SIGNED) \
         FROM `midgardcp_receipt` WHERE `delivery_id` = ?",
    )
    .bind(mail_return_days)
    .bind(mail_return_days)
    .bind(EXPIRY_MARGIN_SECS)
    .bind(delivery_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(Tracked::Unknown);
    };
    let state = ReceiptState::parse(&row.try_get::<String, _>(0)?)?;
    if state != ReceiptState::Sent {
        return Ok(Tracked::Settled(state));
    }
    let mail_id: Option<u64> = row.try_get(1)?;
    let char_id: u32 = row.try_get(2)?;
    let past_expiry = row.try_get::<i64, _>(3)? != 0;
    match mail_id {
        Some(id) => {
            let time: Option<u32> = sqlx::query_scalar("SELECT `time` FROM `mail` WHERE `id` = ?")
                .bind(id)
                .fetch_optional(pool)
                .await?;
            let Some(time) = time else {
                let char_exists: bool =
                    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM `char` WHERE `char_id` = ?)")
                        .bind(char_id)
                        .fetch_one(pool)
                        .await?;
                return Ok(if char_exists && !past_expiry {
                    Tracked::Received
                } else {
                    Tracked::MailGone {
                        char_exists,
                        past_expiry,
                    }
                });
            };
            let attached: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM `mail_attachments` WHERE `id` = ?")
                    .bind(id)
                    .fetch_one(pool)
                    .await?;
            Ok(if attached == 0 {
                Tracked::Received
            } else {
                Tracked::InGame {
                    sent_at: Some(i64::from(time)),
                }
            })
        }
        None => {
            let open: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM `midgardcp_claim` WHERE `delivery_id` = ? AND `state` = 'open'",
            )
            .bind(delivery_id)
            .fetch_one(pool)
            .await?;
            Ok(if open == 0 {
                Tracked::Received
            } else {
                Tracked::InGame { sent_at: None }
            })
        }
    }
}

/// Marks a collected delivery so later checks are cheap.
pub async fn mark_received(pool: &MySqlPool, delivery_id: Uuid) -> Result<(), DeliveryError> {
    sqlx::query("UPDATE `midgardcp_receipt` SET `state` = 'received' WHERE `delivery_id` = ? AND `state` = 'sent'")
        .bind(delivery_id)
        .execute(pool)
        .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecallOutcome {
    /// Taken back: nothing was collected; the reward can go back to the web inbox.
    Recalled,
    /// Already collected; nothing to take back.
    AlreadyReceived,
    /// The recipient is online; try again later (collecting needs an online character).
    RecipientOnline,
    /// The receipt is not in state `sent`.
    NotRecallable(ReceiptState),
    /// The mail does not exist any more; [`track`] decides what that means. Nothing was changed.
    MailGone,
}

/// Takes an uncollected delivery back. RODEX: only while the recipient character is offline, because the char-server
/// reads attachments without a lock, hands them out and deletes them afterwards (`int_mail.cpp` `mapif_Mail_getattach`);
/// a recall in that window would duplicate. Claims: open rows are voided atomically.
pub async fn recall(pool: &MySqlPool, delivery_id: Uuid) -> Result<RecallOutcome, DeliveryError> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "SELECT CAST(`state` AS CHAR), `mail_id`, `char_id` FROM `midgardcp_receipt` WHERE `delivery_id` = ? FOR UPDATE",
    )
    .bind(delivery_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        tx.rollback().await?;
        return Err(DeliveryError::Invalid(format!(
            "no receipt for {delivery_id}"
        )));
    };
    let state = ReceiptState::parse(&row.try_get::<String, _>(0)?)?;
    if state != ReceiptState::Sent {
        tx.rollback().await?;
        return Ok(RecallOutcome::NotRecallable(state));
    }
    let mail_id: Option<u64> = row.try_get(1)?;
    let char_id: u32 = row.try_get(2)?;

    let taken = match mail_id {
        Some(id) => {
            let online: bool = sqlx::query_scalar(
                "SELECT COALESCE(MAX(`online`), 0) <> 0 FROM `char` WHERE `char_id` = ?",
            )
            .bind(char_id)
            .fetch_one(&mut *tx)
            .await?;
            if online {
                tx.rollback().await?;
                return Ok(RecallOutcome::RecipientOnline);
            }
            // Attachments go with the mail (FOREIGN KEY … ON DELETE CASCADE in rAthena's main.sql).
            let deleted = sqlx::query(
                "DELETE FROM `mail` WHERE `id` = ? AND `dest_id` = ? \
                 AND EXISTS (SELECT 1 FROM `mail_attachments` WHERE `id` = ?)",
            )
            .bind(id)
            .bind(char_id)
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                > 0;
            if !deleted {
                let exists: bool =
                    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM `mail` WHERE `id` = ?)")
                        .bind(id)
                        .fetch_one(&mut *tx)
                        .await?;
                if !exists {
                    tx.rollback().await?;
                    return Ok(RecallOutcome::MailGone);
                }
            }
            deleted
        }
        None => {
            let voided = sqlx::query(
                "UPDATE `midgardcp_claim` SET `state` = 'void' WHERE `delivery_id` = ? AND `state` = 'open'",
            )
            .bind(delivery_id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            let claimed: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM `midgardcp_claim` WHERE `delivery_id` = ? AND `state` = 'claimed'",
            )
            .bind(delivery_id)
            .fetch_one(&mut *tx)
            .await?;
            if voided > 0 && claimed > 0 {
                // A bundle that was partly collected: keep the rest void and let an admin decide.
                tx.rollback().await?;
                return Err(DeliveryError::Invalid(
                    "bundle partly claimed; recall it by hand".into(),
                ));
            }
            voided > 0
        }
    };
    let new_state = if taken { "recalled" } else { "received" };
    sqlx::query("UPDATE `midgardcp_receipt` SET `state` = ? WHERE `delivery_id` = ?")
        .bind(new_state)
        .bind(delivery_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(if taken {
        RecallOutcome::Recalled
    } else {
        RecallOutcome::AlreadyReceived
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_follow_packetver() {
        let old = RodexLimits::for_packetver(20140115);
        assert_eq!((old.attachments, old.body_bytes), (1, 199));
        let new = RodexLimits::for_packetver(20180620);
        assert_eq!((new.attachments, new.body_bytes), (5, 499));
    }

    #[test]
    fn item_spec_defaults() {
        let it: ItemSpec = serde_json::from_str(r#"{"nameid": 501, "amount": 10}"#).unwrap();
        assert_eq!(it, ItemSpec::simple(501, 10));
    }
}
