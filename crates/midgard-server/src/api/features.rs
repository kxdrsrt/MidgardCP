//! Optional modules (docs/05-features.md): the config's `[features]` is the default, staff with `site.manage` can
//! override each switch (Postgres `site_setting`, key `features`). Off = no menu entry and the endpoints answer 404.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const KEY: &str = "features";

/// Which modules are on.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct FeaturesView {
    /// Daily login reward.
    pub attendance: bool,
    /// Vote for points.
    #[serde(default)]
    pub vote: bool,
    /// Support tickets.
    #[serde(default)]
    pub tickets: bool,
    /// Discord webhooks for the staff channel.
    #[serde(default)]
    pub discord: bool,
    /// Season rankings with rewards.
    #[serde(default)]
    pub seasons: bool,
    /// Item shop for web currencies.
    #[serde(default)]
    pub shop: bool,
    /// Donations for credits.
    #[serde(default)]
    pub donations: bool,
    /// The page for game launchers (`/launcher`).
    #[serde(default)]
    pub launcher: bool,
    /// Staff page for OdinGuard (anti-cheat flags, machine bans) on realms that run it.
    #[serde(default)]
    pub odinguard: bool,
    /// Widgets and CORS for other websites (`/embed/…`).
    #[serde(default)]
    pub widgets: bool,
}

/// Overrides set in the admin UI; `None` = the config decides.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    attendance: Option<bool>,
    vote: Option<bool>,
    tickets: Option<bool>,
    discord: Option<bool>,
    seasons: Option<bool>,
    shop: Option<bool>,
    donations: Option<bool>,
    launcher: Option<bool>,
    odinguard: Option<bool>,
    widgets: Option<bool>,
}

async fn stored(st: &AppState) -> ApiResult<Stored> {
    Ok(midgard_store::site::get(&st.pg, KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub async fn effective(st: &AppState) -> ApiResult<FeaturesView> {
    let o = stored(st).await?;
    let c = &st.api.config.features;
    Ok(FeaturesView {
        attendance: o.attendance.unwrap_or(c.attendance),
        vote: o.vote.unwrap_or(c.vote),
        tickets: o.tickets.unwrap_or(c.tickets),
        discord: o.discord.unwrap_or(c.discord),
        seasons: o.seasons.unwrap_or(c.seasons),
        shop: o.shop.unwrap_or(c.shop),
        donations: o.donations.unwrap_or(c.donations),
        launcher: o.launcher.unwrap_or(c.launcher),
        odinguard: o.odinguard.unwrap_or(c.odinguard),
        widgets: o.widgets.unwrap_or(c.widgets),
    })
}

/// 404 unless the module is on.
pub async fn need(st: &AppState, on: fn(&FeaturesView) -> bool) -> ApiResult<()> {
    if on(&effective(st).await?) {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

#[derive(Serialize, ToSchema)]
pub struct FeatureSettings {
    /// What is on now.
    current: FeaturesView,
    /// What the config file says.
    config: FeaturesView,
}

/// Module switches (permission `site.manage`).
#[utoipa::path(get, path = "/admin/features", tag = "admin", operation_id = "features",
    responses((status = OK, body = FeatureSettings, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn get(State(st): State<AppState>, s: Staff) -> ApiResult<Json<FeatureSettings>> {
    s.need("site.manage")?;
    let c = &st.api.config.features;
    Ok(Json(FeatureSettings {
        current: effective(&st).await?,
        config: FeaturesView {
            attendance: c.attendance,
            vote: c.vote,
            tickets: c.tickets,
            discord: c.discord,
            seasons: c.seasons,
            shop: c.shop,
            donations: c.donations,
            launcher: c.launcher,
            odinguard: c.odinguard,
            widgets: c.widgets,
        },
    }))
}

/// Switches modules on or off (permission `site.manage`); overrides the config file.
#[utoipa::path(put, path = "/admin/features", tag = "admin", operation_id = "features_save",
    request_body = FeaturesView,
    responses((status = OK, body = FeatureSettings, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn save(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(body): Json<FeaturesView>,
) -> ApiResult<Json<FeatureSettings>> {
    s.need("site.manage")?;
    let doc = Stored {
        attendance: Some(body.attendance),
        vote: Some(body.vote),
        tickets: Some(body.tickets),
        discord: Some(body.discord),
        seasons: Some(body.seasons),
        shop: Some(body.shop),
        donations: Some(body.donations),
        launcher: Some(body.launcher),
        odinguard: Some(body.odinguard),
        widgets: Some(body.widgets),
    };
    let value = serde_json::to_value(&doc)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, KEY, &value, s.auth.account.id).await?;
    audit(&st, &s, "features.saved", "features", None, ip, json!(body)).await?;
    get(State(st), s).await
}
