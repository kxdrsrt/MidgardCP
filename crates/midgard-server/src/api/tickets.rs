//! Support tickets (module `tickets`). Players see only their own tickets (the owner comes from the session, never
//! from the request) and never staff notes; staff with `tickets.manage` work the queue. Text is stored and shown as
//! plain text.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use midgard_store::accounts;
use midgard_store::tickets::{self, CATEGORIES, MessageRow, Opened, Posted, TicketRow};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::admin::{Staff, audit, rfc3339};
use super::features;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
/// Largest picture upload (before re-encoding).
pub const ATTACHMENT_MAX_BYTES: usize = 5 * 1024 * 1024;
pub const ATTACHMENT_PATH: &str = "/api/v1/me/attachments";
/// Uploads nobody sent are dropped after this long.
const DRAFT_HOURS: i32 = 24;

#[derive(Serialize, ToSchema)]
pub struct TicketView {
    id: i64,
    /// `account`, `bug`, `report`, `item`, `other`.
    category: String,
    subject: String,
    realm_id: Option<String>,
    /// `open` (waiting for the team), `answered` (waiting for the player), `closed`.
    state: String,
    /// The player.
    display_name: String,
    /// Staff member who answered first.
    assigned_name: Option<String>,
    /// Messages the player can see.
    messages: i64,
    created_at: String,
    updated_at: String,
}

impl From<TicketRow> for TicketView {
    fn from(t: TicketRow) -> Self {
        Self {
            id: t.id,
            category: t.category,
            subject: t.subject,
            realm_id: t.realm_id,
            state: t.state,
            display_name: t.display_name,
            assigned_name: t.assigned_name,
            messages: t.messages,
            created_at: rfc3339(t.created_at),
            updated_at: rfc3339(t.updated_at),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct TicketMessageView {
    id: i64,
    author_name: Option<String>,
    /// Written by the team.
    staff: bool,
    /// Staff note, never shown to the player.
    internal: bool,
    body: String,
    created_at: String,
    /// Pictures: `GET /attachments/{id}`.
    attachments: Vec<AttachmentView>,
}

#[derive(Serialize, ToSchema)]
pub struct AttachmentView {
    id: String,
    width: i32,
    height: i32,
}

/// The thread with each message's pictures.
fn thread(
    messages: Vec<MessageRow>,
    pictures: Vec<(i64, Uuid, i32, i32)>,
) -> Vec<TicketMessageView> {
    messages
        .into_iter()
        .map(|m| TicketMessageView {
            attachments: pictures
                .iter()
                .filter(|(msg, ..)| *msg == m.id)
                .map(|(_, id, width, height)| AttachmentView {
                    id: id.to_string(),
                    width: *width,
                    height: *height,
                })
                .collect(),
            id: m.id,
            author_name: m.author_name,
            staff: m.staff,
            internal: m.internal,
            body: m.body,
            created_at: rfc3339(m.created_at),
        })
        .collect()
}

/// Attachment ids from a request; a malformed one is `attachment_invalid`.
fn attachment_ids(ids: &[String]) -> ApiResult<Vec<Uuid>> {
    if ids.len() > tickets::MAX_ATTACHMENTS {
        return Err(ApiError::bad("attachment_invalid"));
    }
    ids.iter()
        .map(|i| Uuid::parse_str(i).map_err(|_| ApiError::bad("attachment_invalid")))
        .collect()
}

#[derive(Serialize, ToSchema)]
pub struct TicketDetail {
    ticket: TicketView,
    messages: Vec<TicketMessageView>,
}

fn body_text(s: &str) -> ApiResult<String> {
    let t = s.trim();
    if (1..=5000).contains(&t.chars().count()) {
        Ok(t.to_owned())
    } else {
        Err(ApiError::bad("message_invalid"))
    }
}

fn parse_id(id: &str) -> ApiResult<i64> {
    id.parse().map_err(|_| ApiError::not_found())
}

// ---------- player ----------

/// Your tickets (module `tickets`).
#[utoipa::path(get, path = "/me/tickets", tag = "tickets", operation_id = "tickets",
    responses((status = OK, body = Vec<TicketView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn list(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<Vec<TicketView>>> {
    features::need(&st, |f| f.tickets).await?;
    Ok(Json(
        tickets::list_for_account(&st.pg, auth.account.id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct NewTicket {
    /// `account`, `bug`, `report`, `item`, `other`.
    category: String,
    subject: String,
    /// The realm it is about, if any.
    #[serde(default)]
    realm: Option<String>,
    body: String,
    /// Up to 4 of your uploads (`POST /me/attachments`).
    #[serde(default)]
    attachments: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct TicketCreated {
    id: i64,
}

/// Opens a ticket (at most 3 open at a time; confirmed e-mail address needed).
#[utoipa::path(post, path = "/me/tickets", tag = "tickets", operation_id = "ticket_open", request_body = NewTicket,
    responses((status = OK, body = TicketCreated, description = "Opened"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`email_not_verified`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`too_many_open_tickets`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`category_unknown`, `subject_invalid` (3–120 characters), `message_invalid` (1–5000), `realm_unknown`, `attachment_invalid`")))]
pub async fn open(
    State(st): State<AppState>,
    auth: Authed,
    Json(b): Json<NewTicket>,
) -> ApiResult<Json<TicketCreated>> {
    features::need(&st, |f| f.tickets).await?;
    if !auth.account.email_verified {
        return Err(ApiError::forbidden("email_not_verified"));
    }
    if !CATEGORIES.contains(&b.category.as_str()) {
        return Err(ApiError::bad("category_unknown"));
    }
    let subject = b.subject.trim();
    if !(3..=120).contains(&subject.chars().count()) {
        return Err(ApiError::bad("subject_invalid"));
    }
    let body = body_text(&b.body)?;
    let realm = b.realm.as_deref().filter(|r| !r.is_empty());
    if let Some(r) = realm
        && !st.api.config.realms.iter().any(|c| c.enabled && c.id == r)
    {
        return Err(ApiError::bad("realm_unknown"));
    }
    let attachments = attachment_ids(&b.attachments)?;
    match tickets::open(
        &st.pg,
        auth.account.id,
        &b.category,
        subject,
        realm,
        &body,
        &attachments,
    )
    .await?
    {
        Opened::Created(id) => {
            crate::discord::notify(
                &st,
                crate::discord::Event {
                    kind: "ticket",
                    title: format!("#{id} {}", crate::discord::plain(subject, 120)),
                    text: format!(
                        "{} · {}{}",
                        crate::discord::plain(&auth.account.display_name, 60),
                        b.category,
                        realm.map(|r| format!(" · {r}")).unwrap_or_default()
                    ),
                    path: Some(format!("/admin/tickets/{id}")),
                    color: 0xe8743b,
                    mention: true,
                },
            );
            Ok(Json(TicketCreated { id }))
        }
        Opened::TooManyOpen => Err(ApiError::conflict("too_many_open_tickets")),
        Opened::AttachmentInvalid => Err(ApiError::bad("attachment_invalid")),
    }
}

/// One of your tickets with the thread (without staff notes).
#[utoipa::path(get, path = "/me/tickets/{id}", tag = "tickets", operation_id = "ticket",
    params(("id" = String, Path, description = "Ticket id")),
    responses((status = OK, body = TicketDetail, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such ticket of yours, or module off")))]
pub async fn get(
    State(st): State<AppState>,
    auth: Authed,
    Path(id): Path<String>,
) -> ApiResult<Json<TicketDetail>> {
    features::need(&st, |f| f.tickets).await?;
    let id = parse_id(&id)?;
    let ticket = tickets::get_for_account(&st.pg, auth.account.id, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let messages = tickets::messages(&st.pg, id, false).await?;
    let pictures = tickets::attachments(&st.pg, id, false).await?;
    Ok(Json(TicketDetail {
        ticket: ticket.into(),
        messages: thread(messages, pictures),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct ReplyBody {
    body: String,
    /// Up to 4 of your uploads (`POST /me/attachments`).
    #[serde(default)]
    attachments: Vec<String>,
}

/// Answers your ticket; it goes back to the team.
#[utoipa::path(post, path = "/me/tickets/{id}/messages", tag = "tickets", operation_id = "ticket_reply",
    params(("id" = String, Path, description = "Ticket id")), request_body = ReplyBody,
    responses((status = NO_CONTENT, description = "Sent"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such ticket of yours, or module off"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`ticket_closed`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`message_invalid`, `attachment_invalid`")))]
pub async fn reply(
    State(st): State<AppState>,
    auth: Authed,
    Path(id): Path<String>,
    Json(b): Json<ReplyBody>,
) -> ApiResult<StatusCode> {
    features::need(&st, |f| f.tickets).await?;
    let id = parse_id(&id)?;
    let body = body_text(&b.body)?;
    let t = tickets::get_for_account(&st.pg, auth.account.id, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if t.state == "closed" {
        return Err(ApiError::conflict("ticket_closed"));
    }
    let attachments = attachment_ids(&b.attachments)?;
    match tickets::player_reply(&st.pg, auth.account.id, id, &body, &attachments).await? {
        Posted::Done => Ok(StatusCode::NO_CONTENT),
        Posted::Refused => Err(ApiError::conflict("ticket_closed")),
        Posted::AttachmentInvalid => Err(ApiError::bad("attachment_invalid")),
    }
}

/// Closes your ticket (solved).
#[utoipa::path(post, path = "/me/tickets/{id}/close", tag = "tickets", operation_id = "ticket_close",
    params(("id" = String, Path, description = "Ticket id")),
    responses((status = NO_CONTENT, description = "Closed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such ticket of yours, or module off")))]
pub async fn close(
    State(st): State<AppState>,
    auth: Authed,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    features::need(&st, |f| f.tickets).await?;
    let id = parse_id(&id)?;
    tickets::get_for_account(&st.pg, auth.account.id, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    tickets::set_state(&st.pg, id, Some(auth.account.id), "closed").await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- staff ----------

#[derive(Deserialize, IntoParams)]
pub struct QueueQuery {
    /// `open` (default), `answered` or `closed`.
    state: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct TicketQueue {
    tickets: Vec<TicketView>,
    /// Tickets waiting for the team.
    waiting: i64,
}

/// The ticket queue (permission `tickets.manage`).
#[utoipa::path(get, path = "/admin/tickets", tag = "admin", operation_id = "admin_tickets", params(QueueQuery),
    responses((status = OK, body = TicketQueue, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`tickets.manage`)")))]
pub async fn admin_queue(
    State(st): State<AppState>,
    s: Staff,
    Query(q): Query<QueueQuery>,
) -> ApiResult<Json<TicketQueue>> {
    s.need("tickets.manage")?;
    let state = match q.state.as_deref() {
        None | Some("open") => "open",
        Some("answered") => "answered",
        Some("closed") => "closed",
        Some(_) => return Err(ApiError::bad("state_invalid")),
    };
    Ok(Json(TicketQueue {
        tickets: tickets::queue(&st.pg, state)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
        waiting: tickets::waiting(&st.pg).await?,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct AdminTicketDetail {
    ticket: TicketView,
    /// The player's web account.
    account_id: String,
    messages: Vec<TicketMessageView>,
}

/// A ticket with every message, staff notes included (permission `tickets.manage`).
#[utoipa::path(get, path = "/admin/tickets/{id}", tag = "admin", operation_id = "admin_ticket",
    params(("id" = String, Path, description = "Ticket id")),
    responses((status = OK, body = AdminTicketDetail, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`tickets.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such ticket")))]
pub async fn admin_get(
    State(st): State<AppState>,
    s: Staff,
    Path(id): Path<String>,
) -> ApiResult<Json<AdminTicketDetail>> {
    s.need("tickets.manage")?;
    let id = parse_id(&id)?;
    let t = tickets::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let account_id = t.account_id.to_string();
    let messages = tickets::messages(&st.pg, id, true).await?;
    let pictures = tickets::attachments(&st.pg, id, true).await?;
    Ok(Json(AdminTicketDetail {
        ticket: t.into(),
        account_id,
        messages: thread(messages, pictures),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct StaffReplyBody {
    body: String,
    /// A note for the team only (the player is not told).
    #[serde(default)]
    internal: bool,
    /// Up to 4 of your uploads (`POST /me/attachments`).
    #[serde(default)]
    attachments: Vec<String>,
}

/// Answers a ticket (the player gets an e-mail) or adds a staff note (permission `tickets.manage`).
#[utoipa::path(post, path = "/admin/tickets/{id}/messages", tag = "admin", operation_id = "admin_ticket_reply",
    params(("id" = String, Path, description = "Ticket id")), request_body = StaffReplyBody,
    responses((status = NO_CONTENT, description = "Sent"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`tickets.manage`), or `not_on_yourself`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such ticket"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`ticket_closed` (reopen it first)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`message_invalid`, `attachment_invalid`")))]
pub async fn admin_reply(
    State(st): State<AppState>,
    s: Staff,
    Path(id): Path<String>,
    Json(b): Json<StaffReplyBody>,
) -> ApiResult<StatusCode> {
    s.need("tickets.manage")?;
    let id = parse_id(&id)?;
    let body = body_text(&b.body)?;
    let t = tickets::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if t.account_id == s.auth.account.id {
        return Err(ApiError::forbidden("not_on_yourself"));
    }
    if t.state == "closed" && !b.internal {
        return Err(ApiError::conflict("ticket_closed"));
    }
    let attachments = attachment_ids(&b.attachments)?;
    match tickets::staff_reply(
        &st.pg,
        s.auth.account.id,
        id,
        &body,
        b.internal,
        &attachments,
    )
    .await?
    {
        Posted::Done => {}
        Posted::Refused => return Err(ApiError::not_found()),
        Posted::AttachmentInvalid => return Err(ApiError::bad("attachment_invalid")),
    }
    if !b.internal
        && let Some(player) = accounts::by_id(&st.pg, t.account_id).await?
    {
        let link = format!(
            "{}/me/tickets/{id}",
            st.api.public_url().trim_end_matches('/')
        );
        let m = crate::mail::ticket_answered_mail(
            &player.locale,
            &player.display_name,
            &t.subject,
            &link,
        );
        st.api.mailer.send(&player.email, &m.subject, m.body);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct TicketStateBody {
    /// `open` (reopen) or `closed`.
    state: String,
}

/// Closes or reopens a ticket (permission `tickets.manage`; in the audit log).
#[utoipa::path(post, path = "/admin/tickets/{id}/state", tag = "admin", operation_id = "admin_ticket_state",
    params(("id" = String, Path, description = "Ticket id")), request_body = TicketStateBody,
    responses((status = NO_CONTENT, description = "Changed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`tickets.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such ticket"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`state_invalid`")))]
pub async fn admin_state(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
    Json(b): Json<TicketStateBody>,
) -> ApiResult<StatusCode> {
    s.need("tickets.manage")?;
    let id = parse_id(&id)?;
    if !matches!(b.state.as_str(), "open" | "closed") {
        return Err(ApiError::bad("state_invalid"));
    }
    let t = tickets::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if tickets::set_state(&st.pg, id, None, &b.state).await? {
        let action = if b.state == "closed" {
            "ticket.closed"
        } else {
            "ticket.reopened"
        };
        audit(
            &st,
            &s,
            action,
            &t.account_id.to_string(),
            None,
            ip,
            json!({ "ticket": id, "subject": t.subject }),
        )
        .await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------- attachments ----------

#[derive(Serialize, ToSchema)]
pub struct AttachmentUploaded {
    id: String,
    width: u32,
    height: u32,
}

/// Uploads a picture for a ticket message (the raw file as the body, up to 5 MiB): PNG, JPEG, GIF or WebP, at most
/// 4096 px a side. It is re-encoded as WebP (metadata such as GPS positions is dropped) and kept as your draft until
/// a message sends it (`attachments` of the message); unsent drafts are deleted after a day.
#[utoipa::path(post, path = "/me/attachments", tag = "tickets", operation_id = "attachment_upload",
    request_body(content = Vec<u8>, content_type = "image/png", description = "The picture"),
    responses((status = CREATED, body = AttachmentUploaded, description = "Stored as a draft"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`email_not_verified`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`attachment_limit` (10 unsent pictures)"),
        (status = PAYLOAD_TOO_LARGE, body = Problem, content_type = ERR, description = "`screenshot_too_big` (over 5 MiB)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`screenshot_invalid` (not PNG, JPEG, GIF or WebP), `screenshot_dimensions` (over 4096 px a side or 4096 × 2304 pixels)")))]
pub async fn upload(
    State(st): State<AppState>,
    auth: Authed,
    body: Body,
) -> ApiResult<(StatusCode, Json<AttachmentUploaded>)> {
    features::need(&st, |f| f.tickets).await?;
    if !auth.account.email_verified {
        return Err(ApiError::forbidden("email_not_verified"));
    }
    let bytes = axum::body::to_bytes(body, ATTACHMENT_MAX_BYTES)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "screenshot_too_big"))?;
    // Decoding a big picture takes a moment of CPU: off the async workers.
    let picture =
        tokio::task::spawn_blocking(move || midgard_assets::custom::attachment_webp(&bytes))
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?
            .map_err(|e| match e {
                midgard_assets::custom::PictureError::Format => ApiError::bad("screenshot_invalid"),
                midgard_assets::custom::PictureError::TooLarge { .. } => {
                    ApiError::bad("screenshot_dimensions")
                }
            })?;
    let id = tickets::add_draft(
        &st.pg,
        auth.account.id,
        &picture.webp,
        picture.width,
        picture.height,
    )
    .await?
    .ok_or_else(|| ApiError::conflict("attachment_limit"))?;
    Ok((
        StatusCode::CREATED,
        Json(AttachmentUploaded {
            id: id.to_string(),
            width: picture.width,
            height: picture.height,
        }),
    ))
}

/// Removes one of your unsent pictures.
#[utoipa::path(delete, path = "/me/attachments/{id}", tag = "tickets", operation_id = "attachment_delete",
    params(("id" = String, Path, description = "Attachment id")),
    responses((status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not an unsent picture of yours")))]
pub async fn delete_draft(
    State(st): State<AppState>,
    auth: Authed,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    if tickets::delete_draft(&st.pg, auth.account.id, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found())
    }
}

/// A picture (WebP) for whoever may read its message: the uploader while it is a draft, the ticket's player (not in
/// staff notes), staff with `tickets.manage`. Everyone else gets 404, as if it did not exist.
#[utoipa::path(get, path = "/attachments/{id}", tag = "tickets", operation_id = "attachment",
    params(("id" = String, Path, description = "Attachment id")),
    responses((status = OK, content_type = "image/webp", description = "The picture"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown, not yours, or module off")))]
pub async fn attachment(
    State(st): State<AppState>,
    auth: Authed,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    features::need(&st, |f| f.tickets).await?;
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    let a = tickets::attachment(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let me = auth.account.id;
    let allowed = match a.owner_id {
        None => a.uploader_id == Some(me),
        Some(owner) if owner == me && !a.internal => true,
        Some(_) => {
            let grants = midgard_store::roles::grants(&st.pg, me).await?;
            grants.has("tickets.manage")
                && (!st.api.config.security.require_2fa_for_admins || auth.account.has_totp)
        }
    };
    if !allowed {
        return Err(ApiError::not_found());
    }
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/webp"),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "inline; filename=\"screenshot.webp\"",
            ),
        ],
        a.bytes,
    )
        .into_response())
}

/// Drops unsent uploads once an hour.
pub fn spawn_jobs(st: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            tick.tick().await;
            match tickets::clean_drafts(&st.pg, DRAFT_HOURS).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(n, "removed unsent ticket pictures"),
                Err(e) => tracing::warn!("cleaning unsent ticket pictures failed: {e}"),
            }
        }
    });
}
