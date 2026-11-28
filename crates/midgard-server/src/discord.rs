//! Discord webhooks for the staff channel (module `discord`): new tickets, registrations, staff actions, delivery
//! problems and realm outages. The webhook URL is a credential: it is sealed with the server key and only shown
//! masked. Sending runs in the background, never blocks a request, and retries once after a rate limit.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::app::AppState;

pub const KEY: &str = "discord";
const SEAL_LABEL: &str = "discord-webhook";
pub const EVENTS: &[&str] = &["ticket", "registration", "staff", "delivery", "realm"];
/// Staff actions worth a message (the audit log has all of them).
const STAFF_ACTIONS: &[&str] = &[
    "admin.game_banned",
    "admin.game_unbanned",
    "admin.ip_banned",
    "admin.ip_unbanned",
    "admin.account_locked",
    "admin.account_unlocked",
    "admin.account_deleted",
    "admin.roles_changed",
    "inbox.granted",
    "inbox.revoked",
    "odinguard.machine_banned",
    "odinguard.ban_lifted",
    "odinguard.flag_cleared",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stored {
    /// Sealed webhook URL (base64).
    pub webhook: Option<String>,
    /// Which events are sent.
    pub events: Vec<String>,
    /// Discord role id pinged for tickets and realm outages (digits), if any.
    pub mention_role: Option<String>,
}

pub async fn stored(st: &AppState) -> Stored {
    midgard_store::site::get(&st.pg, KEY)
        .await
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn seal(st: &AppState, url: &str) -> String {
    STANDARD.encode(st.api.key.seal(SEAL_LABEL, url.as_bytes()))
}

pub fn unseal(st: &AppState, sealed: &str) -> Option<String> {
    let bytes = STANDARD.decode(sealed).ok()?;
    String::from_utf8(st.api.key.open(SEAL_LABEL, &bytes).ok()?).ok()
}

/// Only Discord's own webhook endpoints (no requests to arbitrary hosts from the server).
pub fn valid_webhook(url: &str) -> bool {
    let rest = [
        "https://discord.com/api/webhooks/",
        "https://ptb.discord.com/api/webhooks/",
        "https://canary.discord.com/api/webhooks/",
        "https://discordapp.com/api/webhooks/",
    ]
    .iter()
    .find_map(|p| url.strip_prefix(p))
    .or_else(|| test_webhook(url));
    let Some(rest) = rest else {
        return false;
    };
    let mut parts = rest.split('/');
    let id = parts.next().unwrap_or("");
    let token = parts.next().unwrap_or("");
    parts.next().is_none()
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && (20..=100).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Tests post to a local stand-in for Discord.
#[cfg(test)]
fn test_webhook(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    rest.split_once("/api/webhooks/").map(|(_, r)| r)
}

#[cfg(not(test))]
fn test_webhook(_: &str) -> Option<&str> {
    None
}

/// `https://discord.com/api/webhooks/1234…/…wxyz` for display.
pub fn masked(url: &str) -> String {
    let (head, token) = url.rsplit_once('/').unwrap_or((url, ""));
    let tail: String = token
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{head}/…{tail}")
}

/// One message for the staff channel.
pub struct Event {
    pub kind: &'static str,
    pub title: String,
    pub text: String,
    /// Path on this site the message links to.
    pub path: Option<String>,
    /// Sidebar colour (0xRRGGBB).
    pub color: u32,
    pub mention: bool,
}

/// Text from players or staff, shortened and with Discord markdown and mentions defused.
pub fn plain(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars().take(max) {
        if matches!(
            c,
            '*' | '_' | '`' | '~' | '|' | '>' | '#' | '[' | ']' | '(' | ')' | '@' | '\\'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

fn payload(st: &AppState, e: &Event, mention_role: Option<&str>) -> serde_json::Value {
    let site = st.api.public_url().trim_end_matches('/').to_owned();
    let mut embed = json!({ "title": e.title, "description": e.text, "color": e.color });
    if let Some(p) = &e.path {
        embed["url"] = json!(format!("{site}{p}"));
    }
    let role = mention_role.filter(|_| e.mention);
    json!({
        "username": "MidgardCP",
        "content": role.map(|r| format!("<@&{r}>")).unwrap_or_default(),
        "embeds": [embed],
        // Never @everyone or users from text; only the configured role.
        "allowed_mentions": { "parse": [], "roles": role.map(|r| vec![r.to_owned()]).unwrap_or_default() },
    })
}

/// Posts to the webhook; one retry after a 429. `Err` carries the HTTP status (0 = no answer).
pub async fn post(st: &AppState, url: &str, body: &serde_json::Value) -> Result<(), u16> {
    for attempt in 0..2 {
        let res = st
            .api
            .http
            .post(url)
            .timeout(Duration::from_secs(10))
            .json(body)
            .send()
            .await
            .map_err(|_| 0u16)?;
        let status = res.status().as_u16();
        if res.status().is_success() {
            return Ok(());
        }
        if status == 429 && attempt == 0 {
            let wait = res
                .json::<serde_json::Value>()
                .await
                .ok()
                .and_then(|v| v["retry_after"].as_f64())
                .unwrap_or(2.0)
                .clamp(0.5, 30.0);
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
            continue;
        }
        return Err(status);
    }
    Err(429)
}

/// Sends `e` in the background if the module is on, a webhook is set and the event kind is chosen.
pub fn notify(st: &AppState, e: Event) {
    let st = st.clone();
    tokio::spawn(async move {
        match crate::api::features::effective(&st).await {
            Ok(f) if f.discord => {}
            _ => return,
        }
        let cfg = stored(&st).await;
        if !cfg.events.iter().any(|k| k == e.kind) {
            return;
        }
        let Some(url) = cfg.webhook.as_deref().and_then(|s| unseal(&st, s)) else {
            return;
        };
        let body = payload(&st, &e, cfg.mention_role.as_deref());
        if let Err(status) = post(&st, &url, &body).await {
            tracing::warn!(kind = e.kind, status, "discord webhook failed");
        }
    });
}

/// A staff action from the audit log, if it is one the channel should see.
pub fn staff_action(
    st: &AppState,
    actor: &str,
    action: &str,
    target: &str,
    realm: Option<&str>,
    details: &serde_json::Value,
) {
    if !STAFF_ACTIONS.contains(&action) {
        return;
    }
    let reason = details["reason"]
        .as_str()
        .map(|r| format!("\n„{}“", plain(r, 300)))
        .unwrap_or_default();
    let realm = realm.map(|r| format!(" · {r}")).unwrap_or_default();
    let path = uuid::Uuid::parse_str(target)
        .ok()
        .map(|id| format!("/admin/accounts/{id}"));
    notify(
        st,
        Event {
            kind: "staff",
            title: action.to_owned(),
            text: format!("{}{realm}{reason}", plain(actor, 60)),
            path,
            color: 0x8a8f98,
            mention: false,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_urls_and_text() {
        assert!(valid_webhook(
            "https://discord.com/api/webhooks/123456789012345678/AbC-dEf_ghIJKLmnopQRSTuvwx"
        ));
        for bad in [
            "http://discord.com/api/webhooks/1/AbCdEfGhIjKlMnOpQrStUvWx",
            "https://discord.com.evil.test/api/webhooks/1/AbCdEfGhIjKlMnOpQrStUvWx",
            "https://discord.com/api/webhooks/1/AbCdEfGhIjKlMnOpQrStUvWx/extra",
            "https://discord.com/api/webhooks/abc/AbCdEfGhIjKlMnOpQrStUvWx",
            "https://127.0.0.1/api/webhooks/1/AbCdEfGhIjKlMnOpQrStUvWx",
        ] {
            assert!(!valid_webhook(bad), "{bad}");
        }
        assert_eq!(
            masked("https://discord.com/api/webhooks/1/AbCdEfGhIjKlMnOpQrStUvWx"),
            "https://discord.com/api/webhooks/1/…UvWx"
        );
        assert_eq!(plain("@everyone **hi**", 100), "\\@everyone \\*\\*hi\\*\\*");
        assert_eq!(plain("abcdef", 3), "abc…");
    }
}
