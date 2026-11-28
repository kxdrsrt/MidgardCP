//! Staff settings for the Discord webhooks (permission `site.manage`); the sending is in `crate::discord`.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;
use crate::discord::{self, EVENTS, Stored};

const ERR: &str = "application/problem+json";

#[derive(Serialize, ToSchema)]
pub struct DiscordSettingsView {
    /// The webhook, masked (`…/webhooks/123/…wxyz`), or `null`.
    webhook: Option<String>,
    /// Chosen events: `ticket`, `registration`, `staff`, `delivery`, `realm`.
    events: Vec<String>,
    /// Role id pinged for new tickets, delivery problems and realm outages.
    mention_role: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct DiscordSettingsBody {
    /// New webhook URL; `null` keeps the current one, `""` removes it.
    #[serde(default)]
    webhook: Option<String>,
    events: Vec<String>,
    #[serde(default)]
    mention_role: Option<String>,
}

fn view(st: &AppState, s: &Stored) -> DiscordSettingsView {
    DiscordSettingsView {
        webhook: s
            .webhook
            .as_deref()
            .and_then(|w| discord::unseal(st, w))
            .map(|u| discord::masked(&u)),
        events: s.events.clone(),
        mention_role: s.mention_role.clone(),
    }
}

/// Discord webhook settings (permission `site.manage`).
#[utoipa::path(get, path = "/admin/discord", tag = "admin", operation_id = "discord_settings",
    responses((status = OK, body = DiscordSettingsView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn get(State(st): State<AppState>, s: Staff) -> ApiResult<Json<DiscordSettingsView>> {
    s.need("site.manage")?;
    Ok(Json(view(&st, &discord::stored(&st).await)))
}

/// Saves the webhook (sealed with the server key) and the chosen events (permission `site.manage`).
#[utoipa::path(put, path = "/admin/discord", tag = "admin", operation_id = "discord_save",
    request_body = DiscordSettingsBody,
    responses((status = OK, body = DiscordSettingsView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`webhook_invalid` (only https://discord.com/api/webhooks/…), `event_unknown`, `role_invalid`")))]
pub async fn save(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<DiscordSettingsBody>,
) -> ApiResult<Json<DiscordSettingsView>> {
    s.need("site.manage")?;
    if b.events.iter().any(|e| !EVENTS.contains(&e.as_str())) {
        return Err(ApiError::bad("event_unknown"));
    }
    let role = b
        .mention_role
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    if role.is_some_and(|r| r.len() > 20 || !r.bytes().all(|c| c.is_ascii_digit())) {
        return Err(ApiError::bad("role_invalid"));
    }
    let mut doc = discord::stored(&st).await;
    match b.webhook.as_deref().map(str::trim) {
        None => {}
        Some("") => doc.webhook = None,
        Some(url) if discord::valid_webhook(url) => doc.webhook = Some(discord::seal(&st, url)),
        Some(_) => return Err(ApiError::bad("webhook_invalid")),
    }
    doc.events = EVENTS
        .iter()
        .filter(|e| b.events.iter().any(|x| x == *e))
        .map(|e| (*e).to_owned())
        .collect();
    doc.mention_role = role.map(str::to_owned);
    let value = serde_json::to_value(&doc)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, discord::KEY, &value, s.auth.account.id).await?;
    audit(
        &st,
        &s,
        "discord.saved",
        "discord",
        None,
        ip,
        json!({ "webhook": doc.webhook.is_some(), "events": doc.events }),
    )
    .await?;
    Ok(Json(view(&st, &doc)))
}

/// Sends a test message now and reports the result (permission `site.manage`).
#[utoipa::path(post, path = "/admin/discord/test", tag = "admin", operation_id = "discord_test",
    responses((status = NO_CONTENT, description = "Discord accepted it"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`webhook_missing`"),
        (status = BAD_GATEWAY, body = Problem, content_type = ERR, description = "`webhook_rejected` (Discord said no: deleted webhook, wrong token) or `webhook_unreachable`")))]
pub async fn test(State(st): State<AppState>, s: Staff) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    let doc = discord::stored(&st).await;
    let url = doc
        .webhook
        .as_deref()
        .and_then(|w| discord::unseal(&st, w))
        .ok_or_else(|| ApiError::conflict("webhook_missing"))?;
    let body = json!({
        "username": "MidgardCP",
        "embeds": [{ "title": "MidgardCP", "description": format!("Test from {}", discord::plain(&s.auth.account.display_name, 60)), "color": 0x5865f2 }],
        "allowed_mentions": { "parse": [] },
    });
    match discord::post(&st, &url, &body).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(0) => Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "webhook_unreachable",
        )),
        Err(_) => Err(ApiError::new(StatusCode::BAD_GATEWAY, "webhook_rejected")),
    }
}
