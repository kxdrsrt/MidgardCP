//! Daily login reward (module `attendance`): a calendar of 1–31 days; each local day one claim pays the next day's
//! reward into the web inbox (item) or the ledger (points). Staff with `site.manage` edit the calendar.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use jiff::tz::TimeZone;
use midgard_core::DeliveryMode;
use midgard_rathena::delivery::ItemSpec;
use midgard_store::attendance::{self, Claimed, Reward};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::features;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const KEY: &str = "attendance";
/// Currencies a reward may pay (names in the UI's translations).
pub const CURRENCIES: &[&str] = &["event_points", "vote_points", "credits"];
const MAX_DAYS: usize = 31;

/// One day of the calendar: an item stack or points.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RewardBody {
    /// `item` or `points`.
    kind: String,
    /// Items only.
    #[serde(default)]
    nameid: Option<u32>,
    /// Items: 1–30 000; points: 1–1 000 000.
    amount: i64,
    /// Points only: `event_points`, `vote_points` or `credits`.
    #[serde(default)]
    currency: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AttendanceSettings {
    /// 1–31 days; after the last day the calendar starts over.
    calendar: Vec<RewardBody>,
    /// A missed day starts the calendar over (otherwise progress is kept).
    reset_on_miss: bool,
    /// IANA zone in which a day starts; `null` = the first realm's `timezone`, else UTC.
    timezone: Option<String>,
}

impl AttendanceSettings {
    /// Potions and wings every server has, the box on day 7; event points where no realm delivers items.
    fn default_for(items: bool) -> Self {
        let item = |nameid, amount| RewardBody {
            kind: "item".into(),
            nameid: Some(nameid),
            amount,
            currency: None,
        };
        let points = |amount| RewardBody {
            kind: "points".into(),
            nameid: None,
            amount,
            currency: Some("event_points".into()),
        };
        let calendar = if items {
            vec![
                item(501, 10),
                item(502, 10),
                item(503, 10),
                item(504, 5),
                item(505, 3),
                item(601, 10),
                item(603, 1),
            ]
        } else {
            [10, 10, 10, 15, 15, 20, 50]
                .into_iter()
                .map(points)
                .collect()
        };
        Self {
            calendar,
            reset_on_miss: false,
            timezone: None,
        }
    }
}

/// Some enabled realm takes items from the web inbox (RODEX or the courier NPC).
pub(crate) fn items_deliverable(st: &AppState) -> bool {
    st.api
        .config
        .realms
        .iter()
        .any(|r| r.enabled && r.delivery != DeliveryMode::None)
}

/// A reward as staff entered it: well-formed, and items only where a realm delivers them and the item exists.
pub(crate) async fn checked_reward(st: &AppState, b: &RewardBody) -> ApiResult<Reward> {
    let reward = to_reward(b).map_err(ApiError::bad)?;
    if let Reward::Item { nameid, amount } = reward {
        if !items_deliverable(st) {
            return Err(ApiError::bad("no_item_delivery"));
        }
        super::inbox::item_valid_somewhere(st, &ItemSpec::simple(nameid, amount))
            .await
            .map_err(ApiError::bad)?;
    }
    Ok(reward)
}

pub(crate) fn to_reward(b: &RewardBody) -> Result<Reward, &'static str> {
    match b.kind.as_str() {
        "item" => {
            let nameid = b.nameid.ok_or("reward_invalid")?;
            let amount = u32::try_from(b.amount)
                .ok()
                .filter(|a| (1..=30_000).contains(a))
                .ok_or("amount_invalid")?;
            Ok(Reward::Item { nameid, amount })
        }
        "points" => {
            let currency = b
                .currency
                .as_deref()
                .filter(|c| CURRENCIES.contains(c))
                .ok_or("currency_unknown")?;
            if !(1..=1_000_000).contains(&b.amount) {
                return Err("amount_invalid");
            }
            Ok(Reward::Points {
                currency: currency.into(),
                amount: b.amount,
            })
        }
        _ => Err("reward_invalid"),
    }
}

async fn settings(st: &AppState) -> ApiResult<AttendanceSettings> {
    Ok(midgard_store::site::get(&st.pg, KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_else(|| AttendanceSettings::default_for(items_deliverable(st))))
}

fn zone_name(st: &AppState, s: &AttendanceSettings) -> String {
    s.timezone
        .clone()
        .or_else(|| {
            st.api
                .config
                .realms
                .iter()
                .find(|r| r.enabled)
                .and_then(|r| r.timezone.clone())
        })
        .unwrap_or_else(|| "UTC".into())
}

/// Today in the zone, and when tomorrow starts.
fn today(zone: &str) -> (time::Date, String) {
    let tz = crate::woe::zone(Some(zone));
    let d = jiff::Timestamp::now().to_zoned_datetime(tz.clone()).date();
    let next = d
        .tomorrow()
        .ok()
        .and_then(|t| t.to_zoned_datetime(tz).ok())
        .map(|z| z.timestamp().to_string())
        .unwrap_or_default();
    let date = time::Month::try_from(d.month() as u8)
        .ok()
        .and_then(|m| time::Date::from_calendar_date(i32::from(d.year()), m, d.day() as u8).ok())
        .unwrap_or(time::Date::MIN);
    (date, next)
}

#[derive(Serialize, ToSchema)]
pub struct RewardView {
    /// `item` or `points`.
    kind: String,
    nameid: Option<u32>,
    amount: i64,
    currency: Option<String>,
    /// Item name from the first realm's item database.
    name: Option<String>,
}

pub(crate) async fn reward_view(st: &AppState, r: &Reward) -> RewardView {
    match r {
        Reward::Item { nameid, amount } => RewardView {
            kind: "item".into(),
            nameid: Some(*nameid),
            amount: i64::from(*amount),
            currency: None,
            name: super::inbox::item_name(st, *nameid).await,
        },
        Reward::Points { currency, amount } => RewardView {
            kind: "points".into(),
            nameid: None,
            amount: *amount,
            currency: Some(currency.clone()),
            name: None,
        },
    }
}

#[derive(Serialize, ToSchema)]
pub struct DayView {
    reward: RewardView,
    /// `claimed` (this round), `today` (claimable now), `upcoming`.
    state: String,
}

#[derive(Serialize, ToSchema)]
pub struct AttendanceView {
    /// Local date (`YYYY-MM-DD`) in `timezone`.
    today: String,
    timezone: String,
    /// When the next day starts (RFC 3339).
    next_day_at: String,
    claimed_today: bool,
    /// Days in a row up to today or yesterday; 0 = broken.
    streak: i32,
    /// Claims ever.
    total: i64,
    /// Calendar position today pays (or paid), 0-based.
    position: usize,
    reset_on_miss: bool,
    calendar: Vec<DayView>,
}

/// The calendar with today's position (module `attendance`).
#[utoipa::path(get, path = "/me/attendance", tag = "attendance", operation_id = "attendance",
    responses((status = OK, body = AttendanceView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn view(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<AttendanceView>> {
    features::need(&st, |f| f.attendance).await?;
    let s = settings(&st).await?;
    let zone = zone_name(&st, &s);
    let (day, next_day_at) = today(&zone);
    let calendar: Vec<Reward> = s
        .calendar
        .iter()
        .filter_map(|b| to_reward(b).ok())
        .collect();
    let (last, total) = attendance::progress(&st.pg, auth.account.id).await?;
    let claimed_today = last.as_ref().is_some_and(|l| l.day == day);
    let streak = match &last {
        Some(l) if l.day == day || day.previous_day() == Some(l.day) => l.streak,
        _ => 0,
    };
    let position = match &last {
        Some(l) if claimed_today => l.step as usize,
        _ => {
            attendance::next_step(last.as_ref(), total, day, calendar.len(), s.reset_on_miss).1
                as usize
        }
    };
    let mut days = Vec::with_capacity(calendar.len());
    for (i, r) in calendar.iter().enumerate() {
        let state = if i < position || (i == position && claimed_today) {
            "claimed"
        } else if i == position {
            "today"
        } else {
            "upcoming"
        };
        days.push(DayView {
            reward: reward_view(&st, r).await,
            state: state.into(),
        });
    }
    Ok(Json(AttendanceView {
        today: day.to_string(),
        timezone: zone,
        next_day_at,
        claimed_today,
        streak,
        total,
        position,
        reset_on_miss: s.reset_on_miss,
        calendar: days,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct ClaimView {
    /// Calendar day that was paid (1-based).
    day: i32,
    streak: i32,
    reward: RewardView,
}

/// Claims today's reward: items go to the web inbox, points to the wallet (module `attendance`).
#[utoipa::path(post, path = "/me/attendance/claim", tag = "attendance", operation_id = "attendance_claim",
    responses((status = OK, body = ClaimView, description = "Paid"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`email_not_verified`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`already_claimed` (come back when `next_day_at` is reached)")))]
pub async fn claim(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<ClaimView>> {
    features::need(&st, |f| f.attendance).await?;
    if !auth.account.email_verified {
        return Err(ApiError::forbidden("email_not_verified"));
    }
    let s = settings(&st).await?;
    let (day, _) = today(&zone_name(&st, &s));
    let calendar: Vec<Reward> = s
        .calendar
        .iter()
        .filter_map(|b| to_reward(b).ok())
        .collect();
    match attendance::claim(&st.pg, auth.account.id, day, &calendar, s.reset_on_miss).await? {
        Claimed::Paid {
            streak,
            step,
            reward,
        } => Ok(Json(ClaimView {
            day: step + 1,
            streak,
            reward: reward_view(&st, &reward).await,
        })),
        Claimed::AlreadyClaimed => Err(ApiError::conflict("already_claimed")),
    }
}

#[derive(Serialize, ToSchema)]
pub struct RealmDeliveryView {
    id: String,
    name: String,
    /// `rodex` (mail in game), `claim` (courier NPC) or `none`.
    delivery: String,
}

#[derive(Serialize, ToSchema)]
pub struct AttendanceSettingsView {
    settings: AttendanceSettings,
    /// The zone in use (`timezone`, else the first realm's, else UTC).
    timezone_effective: String,
    /// How each realm takes items from the inbox; item days need at least one that is not `none`.
    realms: Vec<RealmDeliveryView>,
}

/// The calendar as configured (permission `site.manage`); works while the module is off.
#[utoipa::path(get, path = "/admin/attendance", tag = "admin", operation_id = "attendance_settings",
    responses((status = OK, body = AttendanceSettingsView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn admin_get(
    State(st): State<AppState>,
    s: Staff,
) -> ApiResult<Json<AttendanceSettingsView>> {
    s.need("site.manage")?;
    let settings = settings(&st).await?;
    let realms = st
        .api
        .config
        .realms
        .iter()
        .filter(|r| r.enabled)
        .map(|r| RealmDeliveryView {
            id: r.id.clone(),
            name: r.name.clone(),
            delivery: match r.delivery {
                DeliveryMode::Rodex => "rodex",
                DeliveryMode::Claim => "claim",
                DeliveryMode::None => "none",
            }
            .into(),
        })
        .collect();
    Ok(Json(AttendanceSettingsView {
        timezone_effective: zone_name(&st, &settings),
        settings,
        realms,
    }))
}

/// Saves the calendar (permission `site.manage`). Items are checked against the realms' item databases.
#[utoipa::path(put, path = "/admin/attendance", tag = "admin", operation_id = "attendance_save",
    request_body = AttendanceSettings,
    responses((status = OK, body = AttendanceSettingsView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`calendar_length`, `reward_invalid`, `amount_invalid`, `currency_unknown`, `no_item_delivery` (no realm has `delivery` = `rodex` or `claim`: use points), `item_unknown`, `item_not_stackable`, `timezone_unknown`")))]
pub async fn admin_save(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(body): Json<AttendanceSettings>,
) -> ApiResult<Json<AttendanceSettingsView>> {
    s.need("site.manage")?;
    if !(1..=MAX_DAYS).contains(&body.calendar.len()) {
        return Err(ApiError::bad("calendar_length"));
    }
    for b in &body.calendar {
        checked_reward(&st, b).await?;
    }
    let timezone = body
        .timezone
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    if let Some(t) = timezone
        && TimeZone::get(t).is_err()
    {
        return Err(ApiError::bad("timezone_unknown"));
    }
    let doc = AttendanceSettings {
        calendar: body.calendar,
        reset_on_miss: body.reset_on_miss,
        timezone: timezone.map(str::to_owned),
    };
    let value = serde_json::to_value(&doc)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, KEY, &value, s.auth.account.id).await?;
    audit(
        &st,
        &s,
        "attendance.saved",
        "attendance",
        None,
        ip,
        json!(doc),
    )
    .await?;
    admin_get(State(st), s).await
}
