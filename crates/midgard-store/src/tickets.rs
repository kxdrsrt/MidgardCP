//! Support tickets (migration 0016). Every query for a player is scoped by `account_id` from the session; staff
//! queries are separate functions, so a player path can never read another account's ticket or a staff note.

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

pub const CATEGORIES: &[&str] = &["account", "bug", "report", "item", "other"];
/// Open tickets one account may have at a time.
pub const MAX_OPEN: i64 = 3;
/// Pictures one message may carry.
pub const MAX_ATTACHMENTS: usize = 4;
/// Uploaded but not yet sent pictures one account may hold.
pub const MAX_DRAFTS: i64 = 10;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TicketRow {
    pub id: i64,
    pub account_id: Uuid,
    pub display_name: String,
    pub category: String,
    pub subject: String,
    pub realm_id: Option<String>,
    pub state: String,
    pub assigned_to: Option<Uuid>,
    pub assigned_name: Option<String>,
    pub messages: i64,
    pub created_at: time::OffsetDateTime,
    pub updated_at: time::OffsetDateTime,
}

const COLS: &str = "t.id, t.account_id, a.display_name, t.category, t.subject, t.realm_id, t.state, t.assigned_to, \
    s.display_name AS assigned_name, \
    (SELECT COUNT(*) FROM ticket_message m WHERE m.ticket_id = t.id AND NOT m.internal) AS messages, \
    t.created_at, t.updated_at \
    FROM ticket t JOIN account a ON a.id = t.account_id LEFT JOIN account s ON s.id = t.assigned_to";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MessageRow {
    pub id: i64,
    pub author_name: Option<String>,
    pub staff: bool,
    pub internal: bool,
    pub body: String,
    pub created_at: time::OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    Created(i64),
    TooManyOpen,
    /// An attachment id is not one of the author's unsent uploads.
    AttachmentInvalid,
}

/// Outcome of adding a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Posted {
    Done,
    /// Not the player's ticket, closed, or gone.
    Refused,
    AttachmentInvalid,
}

/// Binds the author's drafts to a new message (inside the caller's transaction). `false` if any id is not an unsent
/// upload of `author` – the caller rolls back, so nothing is half-sent.
async fn bind(
    conn: &mut sqlx::PgConnection,
    author: Uuid,
    ticket_id: i64,
    message_id: i64,
    ids: &[Uuid],
) -> Result<bool, StoreError> {
    if ids.is_empty() {
        return Ok(true);
    }
    if ids.len() > MAX_ATTACHMENTS {
        return Ok(false);
    }
    let n = sqlx::query(
        "UPDATE ticket_attachment SET ticket_id = $3, message_id = $4 \
         WHERE id = ANY($1) AND uploader_id = $2 AND message_id IS NULL",
    )
    .bind(ids)
    .bind(author)
    .bind(ticket_id)
    .bind(message_id)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(n as usize == ids.len())
}

/// Opens a ticket with its first message. At most [`MAX_OPEN`] open tickets per account (checked under a lock).
pub async fn open(
    pool: &PgPool,
    account_id: Uuid,
    category: &str,
    subject: &str,
    realm_id: Option<&str>,
    body: &str,
    attachments: &[Uuid],
) -> Result<Opened, StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM account WHERE id = $1 FOR UPDATE")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    let open: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ticket WHERE account_id = $1 AND state <> 'closed'",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    if open >= MAX_OPEN {
        return Ok(Opened::TooManyOpen);
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ticket (account_id, category, subject, realm_id) VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(account_id)
    .bind(category)
    .bind(subject)
    .bind(realm_id)
    .fetch_one(&mut *tx)
    .await?;
    let message: i64 = sqlx::query_scalar(
        "INSERT INTO ticket_message (ticket_id, author_id, staff, body) VALUES ($1, $2, false, $3) RETURNING id",
    )
    .bind(id)
    .bind(account_id)
    .bind(body)
    .fetch_one(&mut *tx)
    .await?;
    if !bind(&mut tx, account_id, id, message, attachments).await? {
        return Ok(Opened::AttachmentInvalid);
    }
    tx.commit().await?;
    Ok(Opened::Created(id))
}

/// The account's tickets, newest activity first.
pub async fn list_for_account(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<TicketRow>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} WHERE t.account_id = $1 ORDER BY t.updated_at DESC LIMIT 100"
    )))
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

/// One of the account's tickets (`None` if it does not exist or is not theirs).
pub async fn get_for_account(
    pool: &PgPool,
    account_id: Uuid,
    id: i64,
) -> Result<Option<TicketRow>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} WHERE t.id = $1 AND t.account_id = $2"
    )))
    .bind(id)
    .bind(account_id)
    .fetch_optional(pool)
    .await?)
}

/// Any ticket (staff).
pub async fn get(pool: &PgPool, id: i64) -> Result<Option<TicketRow>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} WHERE t.id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// The queue: tickets in `state` (`open`, `answered`, `closed`), oldest waiting first for open ones.
pub async fn queue(pool: &PgPool, state: &str) -> Result<Vec<TicketRow>, StoreError> {
    let order = if state == "closed" {
        "t.updated_at DESC"
    } else {
        "t.updated_at ASC"
    };
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} WHERE t.state = $1 ORDER BY {order} LIMIT 200"
    )))
    .bind(state)
    .fetch_all(pool)
    .await?)
}

/// Number of tickets waiting for staff.
pub async fn waiting(pool: &PgPool) -> Result<i64, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM ticket WHERE state = 'open'")
            .fetch_one(pool)
            .await?,
    )
}

/// The thread; staff notes only with `with_internal`.
pub async fn messages(
    pool: &PgPool,
    ticket_id: i64,
    with_internal: bool,
) -> Result<Vec<MessageRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT m.id, a.display_name AS author_name, m.staff, m.internal, m.body, m.created_at \
         FROM ticket_message m LEFT JOIN account a ON a.id = m.author_id \
         WHERE m.ticket_id = $1 AND ($2 OR NOT m.internal) ORDER BY m.id",
    )
    .bind(ticket_id)
    .bind(with_internal)
    .fetch_all(pool)
    .await?)
}

/// The player answers their own ticket: back to `open`.
pub async fn player_reply(
    pool: &PgPool,
    account_id: Uuid,
    ticket_id: i64,
    body: &str,
    attachments: &[Uuid],
) -> Result<Posted, StoreError> {
    let mut tx = pool.begin().await?;
    let n = sqlx::query(
        "UPDATE ticket SET state = 'open', updated_at = now() WHERE id = $1 AND account_id = $2 AND state <> 'closed'",
    )
    .bind(ticket_id)
    .bind(account_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n != 1 {
        return Ok(Posted::Refused);
    }
    let message: i64 = sqlx::query_scalar(
        "INSERT INTO ticket_message (ticket_id, author_id, staff, body) VALUES ($1, $2, false, $3) RETURNING id",
    )
    .bind(ticket_id)
    .bind(account_id)
    .bind(body)
    .fetch_one(&mut *tx)
    .await?;
    if !bind(&mut tx, account_id, ticket_id, message, attachments).await? {
        return Ok(Posted::AttachmentInvalid);
    }
    tx.commit().await?;
    Ok(Posted::Done)
}

/// Staff answer (`answered`, and assigned to the author if nobody was) or internal note (state unchanged).
pub async fn staff_reply(
    pool: &PgPool,
    staff_id: Uuid,
    ticket_id: i64,
    body: &str,
    internal: bool,
    attachments: &[Uuid],
) -> Result<Posted, StoreError> {
    let mut tx = pool.begin().await?;
    let n = if internal {
        sqlx::query("UPDATE ticket SET updated_at = now() WHERE id = $1")
            .bind(ticket_id)
            .execute(&mut *tx)
            .await?
    } else {
        sqlx::query(
            "UPDATE ticket SET state = 'answered', assigned_to = COALESCE(assigned_to, $2), updated_at = now() \
             WHERE id = $1",
        )
        .bind(ticket_id)
        .bind(staff_id)
        .execute(&mut *tx)
        .await?
    }
    .rows_affected();
    if n != 1 {
        return Ok(Posted::Refused);
    }
    let message: i64 = sqlx::query_scalar(
        "INSERT INTO ticket_message (ticket_id, author_id, staff, internal, body) VALUES ($1, $2, true, $3, $4) \
         RETURNING id",
    )
    .bind(ticket_id)
    .bind(staff_id)
    .bind(internal)
    .bind(body)
    .fetch_one(&mut *tx)
    .await?;
    if !bind(&mut tx, staff_id, ticket_id, message, attachments).await? {
        return Ok(Posted::AttachmentInvalid);
    }
    tx.commit().await?;
    Ok(Posted::Done)
}

/// Closes (player: own tickets only, `account_id` set) or reopens/closes (staff, `account_id` = None).
pub async fn set_state(
    pool: &PgPool,
    ticket_id: i64,
    account_id: Option<Uuid>,
    state: &str,
) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "UPDATE ticket SET state = $3, updated_at = now() WHERE id = $1 AND ($2::uuid IS NULL OR account_id = $2) \
         AND state <> $3",
    )
    .bind(ticket_id)
    .bind(account_id)
    .bind(state)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

// ---------- attachments ----------

/// Stores an upload as a draft of `uploader`. `None` when the account holds [`MAX_DRAFTS`] unsent uploads already.
pub async fn add_draft(
    pool: &PgPool,
    uploader: Uuid,
    webp: &[u8],
    width: u32,
    height: u32,
) -> Result<Option<Uuid>, StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM account WHERE id = $1 FOR UPDATE")
        .bind(uploader)
        .execute(&mut *tx)
        .await?;
    let drafts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ticket_attachment WHERE uploader_id = $1 AND message_id IS NULL",
    )
    .bind(uploader)
    .fetch_one(&mut *tx)
    .await?;
    if drafts >= MAX_DRAFTS {
        return Ok(None);
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO ticket_attachment (id, uploader_id, width, height, bytes) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(uploader)
    .bind(width as i32)
    .bind(height as i32)
    .bind(webp)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// Removes one of `uploader`'s unsent uploads.
pub async fn delete_draft(pool: &PgPool, uploader: Uuid, id: Uuid) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "DELETE FROM ticket_attachment WHERE id = $1 AND uploader_id = $2 AND message_id IS NULL",
    )
    .bind(id)
    .bind(uploader)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Unsent uploads older than `hours` (and those of deleted accounts) are dropped.
pub async fn clean_drafts(pool: &PgPool, hours: i32) -> Result<u64, StoreError> {
    Ok(sqlx::query(
        "DELETE FROM ticket_attachment WHERE message_id IS NULL \
         AND (uploader_id IS NULL OR created_at < now() - make_interval(hours => $1))",
    )
    .bind(hours)
    .execute(pool)
    .await?
    .rows_affected())
}

/// The pictures of a ticket's messages (staff notes' only `with_internal`): (message id, picture id, width, height).
pub async fn attachments(
    pool: &PgPool,
    ticket_id: i64,
    with_internal: bool,
) -> Result<Vec<(i64, Uuid, i32, i32)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT a.message_id, a.id, a.width, a.height FROM ticket_attachment a \
         JOIN ticket_message m ON m.id = a.message_id \
         WHERE a.ticket_id = $1 AND ($2 OR NOT m.internal) ORDER BY a.message_id, a.created_at, a.id",
    )
    .bind(ticket_id)
    .bind(with_internal)
    .fetch_all(pool)
    .await?)
}

/// One picture with what decides who may see it.
#[derive(Debug, sqlx::FromRow)]
pub struct AttachmentRow {
    pub uploader_id: Option<Uuid>,
    /// The ticket's player; `None` for a draft.
    pub owner_id: Option<Uuid>,
    /// Part of a staff note.
    pub internal: bool,
    pub bytes: Vec<u8>,
}

pub async fn attachment(pool: &PgPool, id: Uuid) -> Result<Option<AttachmentRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT a.uploader_id, t.account_id AS owner_id, COALESCE(m.internal, false) AS internal, a.bytes \
         FROM ticket_attachment a LEFT JOIN ticket t ON t.id = a.ticket_id \
         LEFT JOIN ticket_message m ON m.id = a.message_id WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}
