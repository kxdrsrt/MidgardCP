//! The web inbox (escrow, docs/02-rathena-integration.md §5): rewards wait on the web account until the player sends
//! them to a game account (courier NPC, `delivery = "claim"`) or a character (RODEX mail, `delivery = "rodex"`).
//! Delivery itself is `midgard_delivery` (receipt first, fencing, reconcile, tracking, recall); this module checks
//! ownership and the item against the target realm, and runs the background jobs.

use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use midgard_core::DeliveryMode;
use midgard_rathena::delivery::{ItemSpec, RodexLimits};
use midgard_store::{accounts, escrow};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::admin::{Staff, audit, rfc3339};
use super::game_accounts::realm;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
/// Recall uncollected RODEX mail this long before rAthena would delete it.
const RECALL_MARGIN: Duration = Duration::from_secs(24 * 3600);
/// rAthena's default `mail_return_days` when the realm's conf cannot be read.
const DEFAULT_MAIL_RETURN_DAYS: u32 = 14;
const JOB_EVERY: Duration = Duration::from_secs(60);

/// Item types rAthena never stacks: one item per entry.
const NOT_STACKABLE: &[&str] = &["Weapon", "Armor", "PetEgg", "PetArmor", "ShadowGear"];

/// What the delivery code needs about a realm (write pool, probed capabilities, RODEX limits).
async fn delivery_realm(st: &AppState, realm_id: &str) -> ApiResult<midgard_delivery::Realm> {
    let (cfg, pools) = realm(st, realm_id)?;
    if cfg.delivery == DeliveryMode::None {
        return Err(ApiError::bad("delivery_off"));
    }
    let write = pools
        .write
        .clone()
        .ok_or_else(|| ApiError::bad("realm_read_only"))?;
    let report: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT report FROM realm_capability WHERE realm_id = $1")
            .bind(realm_id)
            .fetch_optional(&st.pg)
            .await
            .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable"))?;
    let caps: midgard_rathena::probe::Capabilities = report
        .and_then(|r| serde_json::from_value(r["capabilities"].clone()).ok())
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable"))?;
    let mail_return_days = cfg
        .data
        .as_ref()
        .and_then(|d| d.local_dir())
        .map(|dir| midgard_yaml::RealmSettings::read(dir).mail_return_days)
        .unwrap_or(DEFAULT_MAIL_RETURN_DAYS);
    Ok(midgard_delivery::Realm {
        id: cfg.id.clone(),
        write,
        caps,
        rodex: (cfg.delivery == DeliveryMode::Rodex)
            .then(|| cfg.packetver.map(RodexLimits::for_packetver))
            .flatten(),
        mail_return_days,
        recall_margin: RECALL_MARGIN,
        sender: "MidgardCP".into(),
    })
}

/// The item must exist in the target realm; equipment and eggs come one per entry, refine only where it can.
fn check_item(
    st_items: Option<&midgard_yaml::ItemDb>,
    item: &ItemSpec,
) -> Result<(), &'static str> {
    let Some(db) = st_items else {
        return Ok(()); // no realm data loaded: the delivery checks amounts; the map server drops unknown ids
    };
    let Some(def) = db.get(item.nameid) else {
        return Err("item_unknown_in_realm");
    };
    if NOT_STACKABLE.contains(&def.kind.as_str()) && item.amount != 1 {
        return Err("item_not_stackable");
    }
    if item.refine > 0 && !def.refineable {
        return Err("item_not_refineable");
    }
    Ok(())
}

/// Valid in at least one enabled realm with item data (or no data loaded anywhere): `item_unknown`,
/// `item_not_stackable`, `item_not_refineable`.
pub(crate) async fn item_valid_somewhere(
    st: &AppState,
    item: &ItemSpec,
) -> Result<(), &'static str> {
    let mut known = None;
    for cfg in st.api.config.realms.iter().filter(|r| r.enabled) {
        if let Some(data) = crate::gamedata::game_data(st, cfg).await {
            let r = check_item(Some(&data.items), item);
            if r.is_ok() {
                return Ok(());
            }
            known.get_or_insert(r);
        }
    }
    match known {
        Some(Err("item_unknown_in_realm")) => Err("item_unknown"),
        Some(Err(code)) => Err(code),
        _ => Ok(()),
    }
}

/// An item's name from the first enabled realm's item database.
pub(crate) async fn item_name(st: &AppState, nameid: u32) -> Option<String> {
    let cfg = st.api.config.realms.iter().find(|r| r.enabled)?;
    let data = crate::gamedata::game_data(st, cfg).await?;
    data.items.get(nameid).map(|i| i.name.clone())
}

#[derive(Serialize, ToSchema)]
pub struct InboxItemView {
    id: String,
    /// Where it came from: `staff`, later `vote`, `attendance`, `shop`, `season`.
    source: String,
    nameid: u32,
    amount: u32,
    refine: u8,
    /// Item name from the first realm's item database, if loaded.
    name: Option<String>,
    /// `pending`, `delivering`, `in_game`, `received`, `needs_review`, `revoked`, `expired`.
    state: String,
    realm_id: Option<String>,
    /// `rodex` or `claim` once sent.
    target: Option<String>,
    game_account_id: Option<i32>,
    char_id: Option<i32>,
    /// Why the last delivery did not go through, or what staff noted.
    note: Option<String>,
    created_at: String,
    updated_at: String,
}

/// The web inbox: waiting entries, then the last 50 delivered ones.
#[utoipa::path(get, path = "/me/inbox", tag = "inbox", operation_id = "inbox",
    responses((status = OK, body = Vec<InboxItemView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in")))]
pub async fn list(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<Vec<InboxItemView>>> {
    let rows = escrow::list_for_account(&st.pg, auth.account.id).await?;
    Ok(Json(views(&st, rows).await))
}

async fn views(st: &AppState, rows: Vec<escrow::InboxRow>) -> Vec<InboxItemView> {
    let data = match st.api.config.realms.iter().find(|r| r.enabled) {
        Some(cfg) => crate::gamedata::game_data(st, cfg).await,
        None => None,
    };
    rows.into_iter()
        .map(|r| {
            let item: Option<ItemSpec> = serde_json::from_value(r.item).ok();
            let (nameid, amount, refine) = item
                .as_ref()
                .map_or((0, 0, 0), |i| (i.nameid, i.amount, i.refine));
            InboxItemView {
                id: r.id.to_string(),
                source: r.source,
                nameid,
                amount,
                refine,
                name: data
                    .as_deref()
                    .and_then(|g| g.items.get(nameid))
                    .map(|i| i.name.clone()),
                state: r.state,
                realm_id: r.realm_id,
                target: r.target,
                game_account_id: r.game_account_id,
                char_id: r.char_id,
                note: r.note,
                created_at: rfc3339(r.created_at),
                updated_at: rfc3339(r.updated_at),
            }
        })
        .collect()
}

/// A web account's inbox as its owner sees it (permission `accounts.view`).
#[utoipa::path(get, path = "/admin/accounts/{id}/inbox", tag = "admin", operation_id = "admin_inbox",
    params(("id" = String, Path, description = "Web account id")),
    responses((status = OK, body = Vec<InboxItemView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`accounts.view`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such account")))]
pub async fn admin_list(
    State(st): State<AppState>,
    s: Staff,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<InboxItemView>>> {
    s.need("accounts.view")?;
    let account = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    accounts::by_id(&st.pg, account)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let rows = escrow::list_for_account(&st.pg, account).await?;
    Ok(Json(views(&st, rows).await))
}

#[derive(Deserialize, ToSchema)]
pub struct RevokeBody {
    /// Shown to the player; also in the audit log.
    reason: String,
}

/// Takes an entry back (permission `inbox.grant`). Waiting entries go straight away; entries waiting at the courier
/// or in the mailbox are recalled first (RODEX only while the character is offline). Collected items stay collected.
#[utoipa::path(post, path = "/admin/accounts/{id}/inbox/{entry}/revoke", tag = "admin", operation_id = "inbox_revoke",
    params(("id" = String, Path, description = "Web account id"), ("entry" = String, Path, description = "Inbox entry id")),
    request_body = RevokeBody,
    responses((status = NO_CONTENT, description = "Revoked"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`inbox.grant`), or `not_on_yourself`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such entry on this account"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`already_received`, `recipient_online` (RODEX: character is online, try later), `not_revocable` (being delivered, under review, or already closed)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`reason_required`"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn revoke(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((id, entry)): Path<(String, String)>,
    Json(body): Json<RevokeBody>,
) -> ApiResult<StatusCode> {
    s.need("inbox.grant")?;
    let account = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    let entry = Uuid::parse_str(&entry).map_err(|_| ApiError::not_found())?;
    if account == s.auth.account.id {
        return Err(ApiError::forbidden("not_on_yourself"));
    }
    let reason = body.reason.trim();
    if !(3..=500).contains(&reason.chars().count()) {
        return Err(ApiError::bad("reason_required"));
    }
    let row = escrow::get(&st.pg, entry)
        .await?
        .filter(|r| r.account_id == account)
        .ok_or_else(ApiError::not_found)?;
    let mut recalled_from = None;
    match row.state.as_str() {
        "pending" => {}
        "in_game" => {
            let (Some(realm_id), Some(delivery_id)) = (row.realm_id.as_deref(), row.delivery_id)
            else {
                return Err(ApiError::conflict("not_revocable"));
            };
            let dr = delivery_realm(&st, realm_id).await?;
            let outcome = midgard_delivery::recall_one(&st.pg, &dr, entry, delivery_id)
                .await
                .map_err(|e| {
                    tracing::warn!("inbox recall {entry}: {e}");
                    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
                })?;
            use midgard_rathena::delivery::RecallOutcome;
            match outcome {
                RecallOutcome::Recalled => recalled_from = Some(realm_id.to_owned()),
                RecallOutcome::AlreadyReceived => {
                    return Err(ApiError::conflict("already_received"));
                }
                RecallOutcome::RecipientOnline => {
                    return Err(ApiError::conflict("recipient_online"));
                }
                RecallOutcome::NotRecallable(_) | RecallOutcome::MailGone => {
                    return Err(ApiError::conflict("not_revocable"));
                }
            }
        }
        "received" => return Err(ApiError::conflict("already_received")),
        _ => return Err(ApiError::conflict("not_revocable")),
    }
    // A delivery the player started in between wins; then the entry is no longer `pending`.
    if !escrow::revoke(&st.pg, entry, account, reason).await? {
        return Err(ApiError::conflict("not_revocable"));
    }
    audit(
        &st,
        &s,
        "inbox.revoked",
        &account.to_string(),
        None,
        ip,
        json!({ "entry": entry, "item": row.item, "recalled_from": recalled_from, "reason": reason }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct DeliverBody {
    realm: String,
    /// One of your linked game accounts in that realm.
    game_account_id: u32,
    /// The character that gets the mail (realms with `delivery = "rodex"`); ignored for the courier.
    char_id: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct DeliverView {
    /// `in_game` (waiting at the courier or in the mailbox), `refused` (nothing was written, see `note`), `unclear`
    /// (shows as "being delivered" until the next check decides).
    outcome: String,
    note: Option<String>,
}

/// Sends an inbox entry to a game account (courier) or character (RODEX).
#[utoipa::path(post, path = "/me/inbox/{id}/deliver", tag = "inbox", operation_id = "inbox_deliver",
    params(("id" = String, Path, description = "Inbox entry id")), request_body = DeliverBody,
    responses((status = OK, body = DeliverView, description = "Sent, refused or unclear"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such entry, not yours, or not waiting"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`delivery_off`, `realm_read_only`, `game_account_not_linked`, `char_required`, `item_unknown_in_realm`, `item_not_stackable`, `item_not_refineable`"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn deliver(
    State(st): State<AppState>,
    auth: Authed,
    Path(id): Path<String>,
    Json(body): Json<DeliverBody>,
) -> ApiResult<Json<DeliverView>> {
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    let row = escrow::get(&st.pg, id)
        .await?
        .filter(|r| r.account_id == auth.account.id && r.state == "pending")
        .ok_or_else(ApiError::not_found)?;
    let (cfg, _) = realm(&st, &body.realm)?;
    let linked = accounts::links(&st.pg, auth.account.id, &body.realm)
        .await?
        .iter()
        .any(|l| l.game_account_id as u32 == body.game_account_id);
    if !linked {
        return Err(ApiError::bad("game_account_not_linked"));
    }
    let target = match cfg.delivery {
        DeliveryMode::Rodex => midgard_delivery::Target::Rodex {
            char_id: body.char_id.ok_or_else(|| ApiError::bad("char_required"))?,
        },
        DeliveryMode::Claim => midgard_delivery::Target::Claim,
        DeliveryMode::None => return Err(ApiError::bad("delivery_off")),
    };
    let item: ItemSpec = serde_json::from_value(row.item.clone())
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    let data = crate::gamedata::game_data(&st, cfg).await;
    check_item(data.as_deref().map(|g| &g.items), &item).map_err(ApiError::bad)?;
    let dr = delivery_realm(&st, &body.realm).await?;
    let title = "Web inbox";
    let outcome = midgard_delivery::deliver(
        &st.pg,
        id,
        auth.account.id,
        &dr,
        body.game_account_id,
        target,
        title,
    )
    .await
    .map_err(|e| {
        tracing::warn!("inbox delivery {id}: {e}");
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
    })?;
    let (outcome, note) = match outcome {
        midgard_delivery::Outcome::InGame => ("in_game", None),
        midgard_delivery::Outcome::NotPending => return Err(ApiError::not_found()),
        midgard_delivery::Outcome::Refused(n) => ("refused", Some(n)),
        midgard_delivery::Outcome::Unclear(n) => ("unclear", Some(n)),
    };
    Ok(Json(DeliverView {
        outcome: outcome.into(),
        note,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct GrantBody {
    nameid: u32,
    amount: u32,
    #[serde(default)]
    refine: u8,
    /// Bound to the character that collects it (rAthena bound type 4), e.g. for event rewards.
    #[serde(default)]
    bound: bool,
    /// Shown to the player (why they get it); also in the audit log.
    reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct GrantView {
    id: String,
}

/// Puts an item into a web account's inbox (permission `inbox.grant`). The item must exist in at least one realm.
#[utoipa::path(post, path = "/admin/accounts/{id}/inbox", tag = "admin", operation_id = "inbox_grant",
    params(("id" = String, Path, description = "Web account id")), request_body = GrantBody,
    responses((status = OK, body = GrantView, description = "In the inbox"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`inbox.grant`), or `not_on_yourself`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such account"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`amount_invalid`, `reason_required`, `item_unknown`, `item_not_stackable`, `item_not_refineable`")))]
pub async fn grant(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
    Json(body): Json<GrantBody>,
) -> ApiResult<Json<GrantView>> {
    s.need("inbox.grant")?;
    let account = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    if account == s.auth.account.id {
        return Err(ApiError::forbidden("not_on_yourself"));
    }
    accounts::by_id(&st.pg, account)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if !(1..=30_000).contains(&body.amount) {
        return Err(ApiError::bad("amount_invalid"));
    }
    let reason = body.reason.trim();
    if !(3..=500).contains(&reason.chars().count()) {
        return Err(ApiError::bad("reason_required"));
    }
    let item = ItemSpec {
        refine: body.refine.min(20),
        bound: if body.bound { 4 } else { 0 },
        ..ItemSpec::simple(body.nameid, body.amount)
    };
    item_valid_somewhere(&st, &item)
        .await
        .map_err(ApiError::bad)?;
    let value = serde_json::to_value(&item)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    let entry = escrow::create(&st.pg, account, "staff", &value).await?;
    escrow::set_note(&st.pg, entry, reason).await?;
    audit(
        &st,
        &s,
        "inbox.granted",
        &account.to_string(),
        None,
        ip,
        json!({ "entry": entry, "nameid": item.nameid, "amount": item.amount, "refine": item.refine, "bound": body.bound, "reason": reason }),
    )
    .await?;
    Ok(Json(GrantView {
        id: entry.to_string(),
    }))
}

/// Reconcile (expired leases → tombstone) and tracking (collected? recall before expiry) for every realm that
/// delivers, every minute.
pub fn spawn_jobs(st: AppState) {
    let any = st
        .api
        .config
        .realms
        .iter()
        .any(|r| r.enabled && r.delivery != DeliveryMode::None);
    if !any {
        return;
    }
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(JOB_EVERY).await;
            let mut realms = std::collections::HashMap::new();
            for cfg in st
                .api
                .config
                .realms
                .iter()
                .filter(|r| r.enabled && r.delivery != DeliveryMode::None)
            {
                match delivery_realm(&st, &cfg.id).await {
                    Ok(r) => {
                        realms.insert(cfg.id.clone(), r);
                    }
                    Err(e) => {
                        tracing::debug!(realm = %cfg.id, "inbox jobs skip the realm: {}", e.code())
                    }
                }
            }
            if realms.is_empty() {
                continue;
            }
            match midgard_delivery::reconcile(&st.pg, &realms, midgard_delivery::DEFAULT_BATCH)
                .await
            {
                Ok(r) if r != midgard_delivery::ReconcileReport::default() => {
                    tracing::info!("inbox reconcile: {r:?}")
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("inbox reconcile: {e}"),
            }
            match midgard_delivery::track(&st.pg, &realms, midgard_delivery::DEFAULT_BATCH).await {
                Ok(r) if r.received + r.recalled + r.escalated + r.needs_review + r.errors > 0 => {
                    if r.needs_review > 0 {
                        crate::discord::notify(
                            &st,
                            crate::discord::Event {
                                kind: "delivery",
                                title: format!("{} deliveries need review", r.needs_review),
                                text: "A web reward may or may not have reached the game; check the receipts.".into(),
                                path: None,
                                color: 0xd83c3e,
                                mention: true,
                            },
                        );
                    }
                    tracing::info!("inbox tracking: {r:?}")
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("inbox tracking: {e}"),
            }
        }
    });
}
