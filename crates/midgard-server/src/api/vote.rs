//! Vote for points (module `vote`): staff list the toplists (GTop100, TopG, or any site with a postback via the
//! generic adapter); players vote through a link that carries their vote token; the site calls
//! `/hooks/vote/{site}/{secret}` and the reward is paid once per cooldown (docs/12-landscape.md §5).
//!
//! Callbacks are not signed by the toplists. They are accepted only with the secret in the URL path, the site's own
//! key where it has one (GTop100 `pingbackkey`), and — if staff set them — from the allowed addresses.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use midgard_core::net::IpNet;
use midgard_store::vote::{self, Callback};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use utoipa::ToSchema;

use super::admin::{Staff, audit, rfc3339};
use super::attendance::{RewardBody, RewardView, checked_reward, reward_view, to_reward};
use super::features;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const KEY: &str = "vote";
const MAX_SITES: usize = 10;
const MAX_BODY: usize = 64 * 1024;
const KINDS: &[&str] = &["gtop100", "topg", "generic"];
/// Callback addresses are dropped after this many days (the vote history stays).
const KEEP_IPS_DAYS: i32 = 90;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct VoteSiteBody {
    /// Stable id in the callback URL: lowercase letters, digits and `-`, 1–32 characters.
    id: String,
    name: String,
    /// `gtop100`, `topg` or `generic`.
    kind: String,
    /// The vote page; `{user}` is replaced with the player's vote token.
    vote_url: String,
    reward: RewardBody,
    /// One reward per site and account in this many hours (1–48).
    cooldown_hours: u32,
    /// GTop100: the "Pingback key" from the site settings there.
    #[serde(default)]
    pingback_key: Option<String>,
    /// Generic: the query or form field that carries the voter (Xtremetop100: `custom`, Top100Arena: `postback`).
    #[serde(default)]
    user_param: Option<String>,
    /// Accept callbacks only from these addresses or networks (empty: any address; the secret still applies).
    #[serde(default)]
    allowed_ips: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSite {
    #[serde(flatten)]
    site: VoteSiteBody,
    secret: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    sites: Vec<StoredSite>,
}

async fn stored(st: &AppState) -> ApiResult<Stored> {
    Ok(midgard_store::site::get(&st.pg, KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn new_secret() -> String {
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn callback_url(st: &AppState, s: &StoredSite) -> String {
    format!(
        "{}/hooks/vote/{}/{}",
        st.api.public_url().trim_end_matches('/'),
        s.site.id,
        s.secret
    )
}

// ---------- player ----------

#[derive(Serialize, ToSchema)]
pub struct VoteSiteView {
    id: String,
    name: String,
    /// The vote page with this account's token.
    vote_url: String,
    reward: RewardView,
    cooldown_hours: u32,
    /// When the next vote here pays again (RFC 3339); `null` = now.
    next_at: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct VoteView {
    sites: Vec<VoteSiteView>,
}

/// Vote links and when each pays again (module `vote`).
#[utoipa::path(get, path = "/me/vote", tag = "vote", operation_id = "vote",
    responses((status = OK, body = VoteView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn view(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<VoteView>> {
    features::need(&st, |f| f.vote).await?;
    let doc = stored(&st).await?;
    let token = vote::token_for(&st.pg, auth.account.id).await?;
    let last: HashMap<String, time::OffsetDateTime> = vote::last_credited(&st.pg, auth.account.id)
        .await?
        .into_iter()
        .collect();
    let now = time::OffsetDateTime::now_utc();
    let mut sites = Vec::new();
    for s in &doc.sites {
        let Ok(reward) = to_reward(&s.site.reward) else {
            continue;
        };
        let next = last
            .get(&s.site.id)
            .map(|t| *t + time::Duration::hours(i64::from(s.site.cooldown_hours)))
            .filter(|t| *t > now);
        sites.push(VoteSiteView {
            id: s.site.id.clone(),
            name: s.site.name.clone(),
            vote_url: s.site.vote_url.replace("{user}", &token),
            reward: reward_view(&st, &reward).await,
            cooldown_hours: s.site.cooldown_hours,
            next_at: next.map(rfc3339),
        });
    }
    Ok(Json(VoteView { sites }))
}

// ---------- staff ----------

#[derive(Serialize, ToSchema)]
pub struct VoteSiteAdminView {
    site: VoteSiteBody,
    /// Paste this into the toplist's postback / pingback setting.
    callback_url: String,
}

#[derive(Serialize, ToSchema)]
pub struct VoteSettingsView {
    sites: Vec<VoteSiteAdminView>,
}

#[derive(Deserialize, ToSchema)]
pub struct VoteSettingsBody {
    sites: Vec<VoteSiteBody>,
}

async fn settings_view(st: &AppState, doc: &Stored) -> VoteSettingsView {
    VoteSettingsView {
        sites: doc
            .sites
            .iter()
            .map(|s| VoteSiteAdminView {
                site: s.site.clone(),
                callback_url: callback_url(st, s),
            })
            .collect(),
    }
}

/// The toplists with their callback URLs (permission `site.manage`); works while the module is off.
#[utoipa::path(get, path = "/admin/vote", tag = "admin", operation_id = "vote_settings",
    responses((status = OK, body = VoteSettingsView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn admin_get(State(st): State<AppState>, s: Staff) -> ApiResult<Json<VoteSettingsView>> {
    s.need("site.manage")?;
    let doc = stored(&st).await?;
    Ok(Json(settings_view(&st, &doc).await))
}

async fn check_site(st: &AppState, s: &VoteSiteBody) -> ApiResult<()> {
    let id_ok = (1..=32).contains(&s.id.len())
        && s.id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !id_ok {
        return Err(ApiError::bad("site_id_invalid"));
    }
    if !(1..=60).contains(&s.name.trim().chars().count()) {
        return Err(ApiError::bad("name_required"));
    }
    if !KINDS.contains(&s.kind.as_str()) {
        return Err(ApiError::bad("site_kind_unknown"));
    }
    let url_ok = (s.vote_url.starts_with("https://") || s.vote_url.starts_with("http://"))
        && s.vote_url.contains("{user}")
        && s.vote_url.len() <= 500;
    if !url_ok {
        return Err(ApiError::bad("vote_url_invalid"));
    }
    if !(1..=48).contains(&s.cooldown_hours) {
        return Err(ApiError::bad("cooldown_invalid"));
    }
    if s.kind == "gtop100"
        && s.pingback_key
            .as_deref()
            .is_none_or(|k| k.trim().is_empty())
    {
        return Err(ApiError::bad("pingback_key_required"));
    }
    if s.kind == "generic" {
        let p = s.user_param.as_deref().unwrap_or("");
        if !(1..=32).contains(&p.len())
            || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(ApiError::bad("user_param_invalid"));
        }
    }
    if s.allowed_ips.len() > 20
        || s.allowed_ips
            .iter()
            .any(|ip| IpNet::parse(ip.trim()).is_none())
    {
        return Err(ApiError::bad("ip_invalid"));
    }
    checked_reward(st, &s.reward).await?;
    Ok(())
}

/// Saves the toplists (permission `site.manage`). A new site gets a new secret; existing ones keep theirs.
#[utoipa::path(put, path = "/admin/vote", tag = "admin", operation_id = "vote_save",
    request_body = VoteSettingsBody,
    responses((status = OK, body = VoteSettingsView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`too_many_sites`, `site_id_taken`, `site_id_invalid`, `name_required`, `site_kind_unknown`, `vote_url_invalid` (needs `{user}`), `cooldown_invalid`, `pingback_key_required`, `user_param_invalid`, `ip_invalid`, reward codes as in `/admin/attendance`")))]
pub async fn admin_save(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(body): Json<VoteSettingsBody>,
) -> ApiResult<Json<VoteSettingsView>> {
    s.need("site.manage")?;
    if body.sites.len() > MAX_SITES {
        return Err(ApiError::bad("too_many_sites"));
    }
    let old = stored(&st).await?;
    let mut sites: Vec<StoredSite> = Vec::new();
    for mut site in body.sites {
        site.name = site.name.trim().to_owned();
        site.allowed_ips = site
            .allowed_ips
            .iter()
            .map(|i| i.trim().to_owned())
            .filter(|i| !i.is_empty())
            .collect();
        check_site(&st, &site).await?;
        if sites.iter().any(|x| x.site.id == site.id) {
            return Err(ApiError::bad("site_id_taken"));
        }
        let secret = old
            .sites
            .iter()
            .find(|o| o.site.id == site.id)
            .map(|o| o.secret.clone())
            .unwrap_or_else(new_secret);
        sites.push(StoredSite { site, secret });
    }
    let doc = Stored { sites };
    let value = serde_json::to_value(&doc)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, KEY, &value, s.auth.account.id).await?;
    // Keys and secrets stay out of the audit log.
    let summary: Vec<_> = doc
        .sites
        .iter()
        .map(|x| json!({ "id": x.site.id, "kind": x.site.kind, "reward": x.site.reward, "cooldown_hours": x.site.cooldown_hours }))
        .collect();
    audit(
        &st,
        &s,
        "vote.saved",
        "vote",
        None,
        ip,
        json!({ "sites": summary }),
    )
    .await?;
    Ok(Json(settings_view(&st, &doc).await))
}

/// A new secret in the site's callback URL; the old one stops working at once (permission `site.manage`).
#[utoipa::path(post, path = "/admin/vote/{id}/rotate", tag = "admin", operation_id = "vote_rotate",
    params(("id" = String, Path, description = "Site id")),
    responses((status = OK, body = VoteSettingsView, description = "New callback URL"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such site")))]
pub async fn admin_rotate(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
) -> ApiResult<Json<VoteSettingsView>> {
    s.need("site.manage")?;
    let mut doc = stored(&st).await?;
    let site = doc
        .sites
        .iter_mut()
        .find(|x| x.site.id == id)
        .ok_or_else(ApiError::not_found)?;
    site.secret = new_secret();
    let value = serde_json::to_value(&doc)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, KEY, &value, s.auth.account.id).await?;
    audit(&st, &s, "vote.secret_rotated", &id, None, ip, json!({})).await?;
    Ok(Json(settings_view(&st, &doc).await))
}

#[derive(Serialize, ToSchema)]
pub struct VoteEventView {
    site_id: String,
    account_id: Option<String>,
    display_name: Option<String>,
    /// `credited`, `cooldown`, `unknown_voter`, `failed`, `no_reward`.
    result: String,
    /// The site's reason for a failed vote.
    detail: Option<String>,
    voter_ip: Option<String>,
    source_ip: Option<String>,
    at: String,
}

/// The newest 100 callbacks, also those that did not pay (permission `site.manage`).
#[utoipa::path(get, path = "/admin/vote/events", tag = "admin", operation_id = "vote_events",
    responses((status = OK, body = Vec<VoteEventView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn admin_events(
    State(st): State<AppState>,
    s: Staff,
) -> ApiResult<Json<Vec<VoteEventView>>> {
    s.need("site.manage")?;
    Ok(Json(
        vote::recent(&st.pg, 100)
            .await?
            .into_iter()
            .map(|e| VoteEventView {
                site_id: e.site_id,
                account_id: e.account_id.map(|a| a.to_string()),
                display_name: e.display_name,
                result: e.result,
                detail: e.detail,
                voter_ip: e.voter_ip,
                source_ip: e.source_ip,
                at: rfc3339(e.created_at),
            })
            .collect(),
    ))
}

// ---------- callback ----------

/// One vote as a toplist reports it.
struct Reported {
    voter: String,
    voter_ip: Option<String>,
    /// `Err(reason)`: the site says it did not count.
    counted: Result<(), String>,
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// GTop100 (https://gtop100.com/test/pingback): JSON `{pingbackkey, Common: [[{ip},{success},{reason},{pb_name}],…]}`
/// or a form with `VoterIP`, `Successful`, `Reason`, `pingUsername`, `pingbackkey`. `success` 0 = counted.
fn parse_gtop100(
    json: Option<&Value>,
    params: &HashMap<String, String>,
) -> (Option<String>, Vec<Reported>) {
    let counted = |success: Option<String>, reason: Option<String>| {
        let ok = success
            .as_deref()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .is_some_and(|n| n == 0);
        if ok {
            Ok(())
        } else {
            Err(reason.unwrap_or_else(|| "not counted".into()))
        }
    };
    if let Some(j) = json {
        let key = j.get("pingbackkey").and_then(text);
        let entries = j
            .get("Common")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .take(50)
                    .map(|entry| {
                        let mut m: HashMap<String, Value> = HashMap::new();
                        for part in entry.as_array().into_iter().flatten() {
                            if let Some(o) = part.as_object() {
                                m.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
                            }
                        }
                        Reported {
                            voter: m.get("pb_name").and_then(text).unwrap_or_default(),
                            voter_ip: m.get("ip").and_then(text),
                            counted: counted(
                                m.get("success").and_then(text),
                                m.get("reason").and_then(text),
                            ),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        return (key, entries);
    }
    let entry = Reported {
        voter: params.get("pingUsername").cloned().unwrap_or_default(),
        voter_ip: params.get("VoterIP").cloned(),
        counted: counted(
            params.get("Successful").cloned(),
            params.get("Reason").cloned(),
        ),
    };
    (params.get("pingbackkey").cloned(), vec![entry])
}

fn reply(status: StatusCode, body: &'static str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], body).into_response()
}

/// `GET|POST /hooks/vote/{site}/{secret}`: the toplist's callback. Answers 200 for every authentic call (also when
/// nothing is paid, so the site does not retry), 404 for an unknown site or secret, 403 for a wrong key or address.
pub async fn hook(
    State(st): State<AppState>,
    Path((site_id, secret)): Path<(String, String)>,
    req: Request,
) -> Response {
    let source = super::client_ip(req.extensions(), req.headers(), &st.api.trusted);
    match handle(&st, &site_id, &secret, source, req).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(site = %site_id, source = ?source, "vote callback: {}", e.code());
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response()
        }
    }
}

async fn handle(
    st: &AppState,
    site_id: &str,
    secret: &str,
    source: Option<IpAddr>,
    req: Request,
) -> ApiResult<Response> {
    if !features::effective(st).await?.vote {
        return Ok(reply(StatusCode::NOT_FOUND, "not found"));
    }
    let doc = stored(st).await?;
    let Some(site) = doc
        .sites
        .iter()
        .find(|s| s.site.id == site_id && bool::from(s.secret.as_bytes().ct_eq(secret.as_bytes())))
    else {
        return Ok(reply(StatusCode::NOT_FOUND, "not found"));
    };
    let s = &site.site;
    if !s.allowed_ips.is_empty() {
        let allowed = source.is_some_and(|ip| {
            s.allowed_ips
                .iter()
                .filter_map(|n| IpNet::parse(n))
                .any(|n| n.contains(ip))
        });
        if !allowed {
            tracing::warn!(site = %site_id, source = ?source, "vote callback from an address that is not allowed");
            return Ok(reply(StatusCode::FORBIDDEN, "address not allowed"));
        }
    }
    let json_body = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.starts_with("application/json"));
    let mut params: HashMap<String, String> = req
        .uri()
        .query()
        .and_then(|q| serde_urlencoded::from_str(q).ok())
        .unwrap_or_default();
    let body = axum::body::to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| ApiError::bad("body_invalid"))?;
    let json: Option<Value> = if json_body {
        match serde_json::from_slice(&body) {
            Ok(v) => Some(v),
            Err(_) => return Ok(reply(StatusCode::BAD_REQUEST, "invalid JSON")),
        }
    } else {
        if !body.is_empty()
            && let Ok(form) = serde_urlencoded::from_bytes::<HashMap<String, String>>(&body)
        {
            params.extend(form);
        }
        None
    };
    let reported = match s.kind.as_str() {
        "gtop100" => {
            let (key, entries) = parse_gtop100(json.as_ref(), &params);
            let expected = s.pingback_key.as_deref().unwrap_or_default();
            let key_ok = !expected.is_empty()
                && key.is_some_and(|k| bool::from(k.as_bytes().ct_eq(expected.as_bytes())));
            if !key_ok {
                tracing::warn!(site = %site_id, source = ?source, "vote callback with a wrong pingback key");
                return Ok(reply(StatusCode::FORBIDDEN, "invalid pingback key"));
            }
            entries
        }
        // https://topg.org/postback-help: `?p_resp=NAME&ip=IP`, only for counted votes.
        "topg" => vec![Reported {
            voter: params.get("p_resp").cloned().unwrap_or_default(),
            voter_ip: params.get("ip").cloned(),
            counted: Ok(()),
        }],
        _ => {
            let field = s.user_param.as_deref().unwrap_or("user");
            vec![Reported {
                voter: params.get(field).cloned().unwrap_or_default(),
                voter_ip: params.get("ip").or_else(|| params.get("votingip")).cloned(),
                counted: Ok(()),
            }]
        }
    };
    let reward = to_reward(&s.reward).map_err(ApiError::bad)?;
    let source_text = source.map(|ip| ip.to_string());
    for r in &reported {
        let outcome = vote::record(
            &st.pg,
            &Callback {
                site_id: &s.id,
                voter: &r.voter,
                voter_ip: r.voter_ip.as_deref(),
                source_ip: source_text.as_deref(),
                counted: r.counted.as_ref().map(|_| ()).map_err(String::as_str),
                cooldown: Duration::from_secs(u64::from(s.cooldown_hours) * 3600),
                reward: &reward,
            },
        )
        .await?;
        tracing::debug!(site = %site_id, outcome = outcome.as_str(), "vote callback");
    }
    Ok(reply(StatusCode::OK, "OK"))
}

/// Drops callback addresses older than 90 days, once a day.
pub fn spawn_jobs(st: AppState) {
    tokio::spawn(async move {
        loop {
            match vote::prune_ips(&st.pg, KEEP_IPS_DAYS).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("vote log: dropped the addresses of {n} old callbacks"),
                Err(e) => tracing::warn!("vote log pruning: {e}"),
            }
            tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
        }
    });
}
