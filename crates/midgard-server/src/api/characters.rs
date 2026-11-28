//! The signed-in player's characters per realm, and self-service fixes (offline characters only).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use midgard_rathena::characters::{self as ch, FixOutcome};
use midgard_rathena::jobs;
use midgard_store::{accounts, profiles};
use midgard_yaml::ItemDb;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};

use super::game_accounts::realm;
use super::{ApiError, ApiResult, Authed, ClientIp, Limits, Problem};
use crate::app::AppState;

#[derive(Serialize, ToSchema)]
pub struct CharView {
    char_id: u32,
    /// Game account (`login.account_id`).
    account_id: u32,
    userid: String,
    slot: u32,
    name: String,
    class: u16,
    class_name: String,
    base_level: u32,
    job_level: u32,
    zeny: i64,
    guild: Option<String>,
    last_map: String,
    online: bool,
    deleting: bool,
}

#[derive(Serialize, ToSchema)]
pub struct StatsView {
    str: u32,
    agi: u32,
    vit: u32,
    int: u32,
    dex: u32,
    luk: u32,
    max_hp: i64,
    max_sp: i64,
    status_point: i64,
    skill_point: i64,
}

#[derive(Serialize, ToSchema)]
pub struct EquipView {
    item_id: u32,
    /// From the realm's item database; `Item <id>` without realm data.
    name: String,
    /// `head_top`, `head_mid`, `head_low`, `weapon`, `shield`, `armor`, `garment`, `shoes`, `acc_r`, `acc_l`,
    /// `ammo`, `costume_*`, `shadow_*`.
    positions: Vec<String>,
    refine: u32,
    slots: u8,
    cards: Vec<CardView>,
    /// Random options `(id, value)`.
    options: Vec<[i32; 2]>,
}

#[derive(Serialize, ToSchema)]
pub struct CardView {
    item_id: u32,
    name: String,
}

#[derive(Serialize, ToSchema)]
pub struct CharDetailView {
    #[serde(flatten)]
    summary: CharView,
    stats: StatsView,
    save_map: String,
    equipment: Vec<EquipView>,
}

/// EQP_* bits (mmo.hpp `enum equip_pos`).
const POSITIONS: &[(u32, &str)] = &[
    (0x100, "head_top"),
    (0x200, "head_mid"),
    (0x1, "head_low"),
    (0x2, "weapon"),
    (0x20, "shield"),
    (0x10, "armor"),
    (0x4, "garment"),
    (0x40, "shoes"),
    (0x8, "acc_r"),
    (0x80, "acc_l"),
    (0x8000, "ammo"),
    (0x400, "costume_head_top"),
    (0x800, "costume_head_mid"),
    (0x1000, "costume_head_low"),
    (0x2000, "costume_garment"),
    (0x10000, "shadow_armor"),
    (0x20000, "shadow_weapon"),
    (0x40000, "shadow_shield"),
    (0x80000, "shadow_shoes"),
    (0x100000, "shadow_acc_r"),
    (0x200000, "shadow_acc_l"),
];

fn positions(mask: u32) -> Vec<String> {
    POSITIONS
        .iter()
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, n)| (*n).to_string())
        .collect()
}

/// Position in the game's equipment window (the order of `POSITIONS`).
fn slot_order(mask: u32) -> usize {
    POSITIONS
        .iter()
        .position(|(bit, _)| mask & bit != 0)
        .unwrap_or(POSITIONS.len())
}

fn class_name(id: u16) -> String {
    jobs::job_name(id).map_or_else(|| format!("Class {id}"), str::to_string)
}

/// Game accounts of this web account in the realm: `(account_id, userid)`.
pub(super) async fn owned(
    st: &AppState,
    auth: &Authed,
    realm_id: &str,
) -> ApiResult<Vec<(u32, String)>> {
    Ok(accounts::links(&st.pg, auth.account.id, realm_id)
        .await?
        .into_iter()
        .map(|l| (l.game_account_id as u32, l.userid))
        .collect())
}

pub(super) fn unavailable(realm: &str, e: impl std::fmt::Display) -> ApiError {
    tracing::warn!(realm, "realm query failed: {e}");
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
}

fn view(c: ch::CharSummary, owned: &[(u32, String)]) -> CharView {
    CharView {
        userid: owned
            .iter()
            .find(|(id, _)| *id == c.account_id)
            .map(|(_, u)| u.clone())
            .unwrap_or_default(),
        char_id: c.char_id,
        account_id: c.account_id,
        slot: c.slot,
        class_name: class_name(c.class),
        class: c.class,
        name: c.name,
        base_level: c.base_level,
        job_level: c.job_level,
        zeny: c.zeny,
        guild: c.guild,
        last_map: c.last_map,
        online: c.online,
        deleting: c.deleting,
    }
}

/// Equipment in the order of the game's equipment window, with names from the realm's item database.
fn equipment_views(db: Option<&ItemDb>, items: &[ch::EquipItem]) -> Vec<EquipView> {
    let name = |id: u32| {
        db.and_then(|db| db.get(id))
            .map_or_else(|| format!("Item {id}"), |i| i.name.clone())
    };
    let mut items: Vec<_> = items.iter().collect();
    items.sort_by_key(|e| slot_order(e.slots));
    items
        .into_iter()
        .map(|e| EquipView {
            item_id: e.nameid,
            name: name(e.nameid),
            positions: positions(e.slots),
            refine: e.refine,
            slots: db.and_then(|db| db.get(e.nameid)).map_or(0, |i| i.slots),
            cards: e
                .cards
                .iter()
                .map(|&c| CardView {
                    item_id: c,
                    name: name(c),
                })
                .collect(),
            options: e.options.iter().map(|&(i, v)| [i, v]).collect(),
        })
        .collect()
}

const REALM: &str = "Realm id";

/// Characters of every game account linked to this web account in the realm.
#[utoipa::path(operation_id = "list_characters", get, path = "/me/realms/{realm}/characters", tag = "characters",
    params(("realm" = String, Path, description = REALM)),
    responses((status = OK, body = Vec<CharView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn list(
    State(st): State<AppState>,
    auth: Authed,
    Path(realm_id): Path<String>,
) -> ApiResult<Json<Vec<CharView>>> {
    let (_, pools) = realm(&st, &realm_id)?;
    let owned = owned(&st, &auth, &realm_id).await?;
    let ids: Vec<u32> = owned.iter().map(|o| o.0).collect();
    let chars = ch::list(&pools.read, &ids)
        .await
        .map_err(|e| unavailable(&realm_id, e))?;
    Ok(Json(chars.into_iter().map(|c| view(c, &owned)).collect()))
}

/// One character with stats and equipment. Characters of other accounts answer 404.
#[utoipa::path(operation_id = "character_detail", get, path = "/me/realms/{realm}/characters/{char_id}", tag = "characters",
    params(("realm" = String, Path, description = REALM), ("char_id" = u32, Path, description = "Character id")),
    responses((status = OK, body = CharDetailView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found or not yours"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn detail(
    State(st): State<AppState>,
    auth: Authed,
    Path((realm_id, char_id)): Path<(String, u32)>,
) -> ApiResult<Json<CharDetailView>> {
    let (cfg, pools) = realm(&st, &realm_id)?;
    let owned = owned(&st, &auth, &realm_id).await?;
    let ids: Vec<u32> = owned.iter().map(|o| o.0).collect();
    let d = ch::detail(&pools.read, &ids, char_id)
        .await
        .map_err(|e| unavailable(&realm_id, e))?
        .ok_or_else(ApiError::not_found)?;
    let data = crate::gamedata::game_data(&st, cfg).await;
    let equipment = equipment_views(data.as_deref().map(|g| &g.items), &d.equipment);
    let s = d.stats;
    Ok(Json(CharDetailView {
        summary: view(d.summary, &owned),
        stats: StatsView {
            str: s.str,
            agi: s.agi,
            vit: s.vit,
            int: s.int,
            dex: s.dex,
            luk: s.luk,
            max_hp: s.max_hp,
            max_sp: s.max_sp,
            status_point: s.status_point,
            skill_point: s.skill_point,
        },
        save_map: d.save_map,
        equipment,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct FixBody {
    /// `reset_position` (to the save point) or `reset_look` (hair and clothes colour, outfit).
    action: String,
}

#[derive(Deserialize, ToSchema)]
pub struct SwapBody {
    a: u32,
    b: u32,
}

#[derive(Serialize, ToSchema)]
pub struct FixResult {
    /// Always `done`; an online character answers 409 `character_online`.
    status: String,
}

async fn apply(
    st: &AppState,
    ip: ClientIp,
    auth: &Authed,
    realm_id: &str,
    action: &'static str,
    target: String,
    run: impl AsyncFnOnce(&sqlx::MySqlPool, &[u32]) -> Result<FixOutcome, sqlx::Error>,
) -> ApiResult<Json<FixResult>> {
    let (_, pools) = realm(st, realm_id)?;
    let write = pools.write.as_ref().ok_or(ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "realm_read_only",
    ))?;
    Limits::check(
        &st.api.limits.link_account,
        format!("selfhelp:{}", auth.account.id),
    )?;
    let ids: Vec<u32> = owned(st, auth, realm_id)
        .await?
        .iter()
        .map(|o| o.0)
        .collect();
    match run(write, &ids)
        .await
        .map_err(|e| unavailable(realm_id, e))?
    {
        FixOutcome::Done => {
            accounts::audit(
                &st.pg,
                Some(auth.account.id),
                action,
                Some(&target),
                Some(realm_id),
                ip.0,
                json!({}),
            )
            .await?;
            Ok(Json(FixResult {
                status: "done".into(),
            }))
        }
        FixOutcome::Online => Err(ApiError::conflict("character_online")),
        FixOutcome::NotFound => Err(ApiError::not_found()),
        FixOutcome::NoSavePoint => Err(ApiError::conflict("no_save_point")),
    }
}

/// Self-service fix for an offline character.
#[utoipa::path(operation_id = "fix_character", post, path = "/me/realms/{realm}/characters/{char_id}/fix", tag = "characters",
    params(("realm" = String, Path, description = REALM), ("char_id" = u32, Path, description = "Character id")),
    request_body = FixBody,
    responses((status = OK, body = FixResult, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found or not yours"),
        (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "The character is online (`character_online`) or has no save point (`no_save_point`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Unknown action"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable or read-only")))]
pub async fn fix(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Path((realm_id, char_id)): Path<(String, u32)>,
    Json(b): Json<FixBody>,
) -> ApiResult<Json<FixResult>> {
    let (action, reset): (&'static str, bool) = match b.action.as_str() {
        "reset_position" => ("character.reset_position", true),
        "reset_look" => ("character.reset_look", false),
        _ => return Err(ApiError::bad("action_invalid")),
    };
    apply(
        &st,
        ip,
        &auth,
        &realm_id,
        action,
        char_id.to_string(),
        async |w, ids| {
            if reset {
                ch::reset_position(w, ids, char_id).await
            } else {
                ch::reset_look(w, ids, char_id).await
            }
        },
    )
    .await
}

/// Swaps the slots of two offline characters of the same game account.
#[utoipa::path(operation_id = "swap_character_slots", post, path = "/me/realms/{realm}/characters/swap-slots", tag = "characters",
    params(("realm" = String, Path, description = REALM)),
    request_body = SwapBody,
    responses((status = OK, body = FixResult, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found, not yours or not on one game account"),
        (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "A character is online"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable or read-only")))]
pub async fn swap_slots(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Path(realm_id): Path<String>,
    Json(b): Json<SwapBody>,
) -> ApiResult<Json<FixResult>> {
    apply(
        &st,
        ip,
        &auth,
        &realm_id,
        "character.swap_slots",
        format!("{},{}", b.a, b.b),
        async |w, ids| ch::swap_slots(w, ids, b.a, b.b).await,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::slot_order;

    #[test]
    fn equipment_follows_the_equip_window() {
        let mut masks = vec![0x80, 0x4, 0x1, 0x22, 0x100, 0x8, 0x10];
        masks.sort_by_key(|&m| slot_order(m));
        assert_eq!(masks, [0x100, 0x1, 0x22, 0x10, 0x4, 0x8, 0x80]);
    }

    #[test]
    fn positions_of_a_two_handed_weapon_and_a_full_headgear() {
        assert_eq!(super::positions(0x22), ["weapon", "shield"]);
        assert_eq!(
            super::positions(0x301),
            ["head_top", "head_mid", "head_low"]
        );
    }
}

// ---------- public profiles ----------

#[derive(Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct PrivacyView {
    /// Missing fields count as `false`. Anyone can see the character at `/c/<realm>/<name>`; rankings link to it.
    public: bool,
    /// The public profile also lists equipment (refine, cards).
    show_equipment: bool,
}

/// Is `char_id` a character of this web account in the realm? (Same rule as every other `/me/…/{char_id}` route.)
async fn own_char(st: &AppState, auth: &Authed, realm_id: &str, char_id: u32) -> ApiResult<()> {
    let (_, pools) = realm(st, realm_id)?;
    let owned = owned(st, auth, realm_id).await?;
    let ids: Vec<u32> = owned.iter().map(|o| o.0).collect();
    let chars = ch::list(&pools.read, &ids)
        .await
        .map_err(|e| unavailable(realm_id, e))?;
    if chars.iter().any(|c| c.char_id == char_id) {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

/// Who may see this character (private by default).
#[utoipa::path(operation_id = "character_privacy", get, path = "/me/realms/{realm}/characters/{char_id}/privacy", tag = "characters",
    params(("realm" = String, Path, description = "Realm id"), ("char_id" = u32, Path, description = "Character id")),
    responses((status = OK, body = PrivacyView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not your character"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn privacy(
    State(st): State<AppState>,
    auth: Authed,
    Path((realm_id, char_id)): Path<(String, u32)>,
) -> ApiResult<Json<PrivacyView>> {
    own_char(&st, &auth, &realm_id, char_id).await?;
    let p = profiles::get(&st.pg, auth.account.id, &realm_id, char_id).await?;
    Ok(Json(PrivacyView {
        public: p.public,
        show_equipment: p.show_equipment,
    }))
}

/// Makes a character's profile public or private.
#[utoipa::path(operation_id = "set_character_privacy", put, path = "/me/realms/{realm}/characters/{char_id}/privacy", tag = "characters",
    params(("realm" = String, Path, description = "Realm id"), ("char_id" = u32, Path, description = "Character id")),
    request_body = PrivacyView,
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not your character"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn set_privacy(
    State(st): State<AppState>,
    auth: Authed,
    Path((realm_id, char_id)): Path<(String, u32)>,
    Json(b): Json<PrivacyView>,
) -> ApiResult<StatusCode> {
    own_char(&st, &auth, &realm_id, char_id).await?;
    profiles::set(
        &st.pg,
        auth.account.id,
        &realm_id,
        char_id,
        profiles::Privacy {
            public: b.public,
            show_equipment: b.public && b.show_equipment,
        },
    )
    .await?;
    st.api.cache.forget(&format!("profiles:{realm_id}"));
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct GuildRef {
    id: u32,
    name: String,
    /// For `/media/emblem/<realm>/<id>.webp?v=<emblem_id>`; 0 = none.
    emblem_id: u32,
}

#[derive(Serialize, ToSchema)]
pub struct ProfileView {
    name: String,
    class: u16,
    class_name: String,
    base_level: u32,
    job_level: u32,
    guild: Option<GuildRef>,
    online: bool,
    /// `null` unless the owner shows equipment.
    equipment: Option<Vec<EquipView>>,
}

/// A character's public profile (only if its owner made it public).
#[utoipa::path(operation_id = "character_profile", get, path = "/realms/{realm}/profiles/{name}", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), ("name" = String, Path, description = "Character name")),
    responses((status = OK, body = ProfileView, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "No such character, or the profile is private"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn profile(
    State(st): State<AppState>,
    Path((realm_id, name)): Path<(String, String)>,
) -> ApiResult<Json<ProfileView>> {
    let (cfg, pools) = realm(&st, &realm_id)?;
    if name.is_empty() || name.chars().count() > 30 {
        return Err(ApiError::not_found());
    }
    let (c, guild_id, emblem_id) = ch::by_name(&pools.read, &name)
        .await
        .map_err(|e| unavailable(&realm_id, e))?
        .ok_or_else(ApiError::not_found)?;
    // Same answer for "no such character" and "private": a profile must not reveal that a name exists.
    let privacy = profiles::visible(&st.pg, &realm_id, c.char_id, c.account_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let equipment = if privacy.show_equipment {
        let worn = ch::equipment(&pools.read, c.char_id)
            .await
            .map_err(|e| unavailable(&realm_id, e))?;
        let data = crate::gamedata::game_data(&st, cfg).await;
        Some(equipment_views(data.as_deref().map(|g| &g.items), &worn))
    } else {
        None
    };
    Ok(Json(ProfileView {
        class_name: class_name(c.class),
        class: c.class,
        name: c.name,
        base_level: c.base_level,
        job_level: c.job_level,
        guild: c.guild.map(|name| GuildRef {
            id: guild_id,
            name,
            emblem_id,
        }),
        online: c.online,
        equipment,
    }))
}

/// A PNG answer for a character picture; private (owner) or public (profile) caching.
pub(super) fn png_response(png: Vec<u8>, public: bool) -> axum::response::Response {
    use axum::response::IntoResponse;
    let cache = if public {
        "public, max-age=300"
    } else {
        "private, max-age=300"
    };
    (
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, cache),
        ],
        png,
    )
        .into_response()
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PoseQuery {
    /// Direction 0–7 like the game: 0 faces the viewer, 2 west, 4 back, 6 east (default 0).
    dir: Option<u8>,
    /// `stand` (default), `walk` (animated PNG) or `sit`.
    pose: Option<String>,
}

/// The pose from the query; 422 `pose_invalid` for a direction above 7 or an unknown motion.
pub(super) fn pose(dir: Option<u8>, motion: Option<&str>) -> ApiResult<crate::preview::Pose> {
    crate::preview::Pose::from_query(dir, motion).ok_or(ApiError::bad("pose_invalid"))
}

pub(super) fn preview_error(e: crate::preview::PreviewError) -> ApiError {
    match e {
        crate::preview::PreviewError::Off => ApiError::new(StatusCode::NOT_FOUND, "preview_off"),
        e => {
            tracing::warn!("character picture: {e}");
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "preview_unavailable")
        }
    }
}

/// The character as the game draws it, in any of its eight directions, when `preview.zrenderer_url` is set.
#[utoipa::path(operation_id = "character_look", get, path = "/me/realms/{realm}/characters/{char_id}/look", tag = "characters",
    params(("realm" = String, Path, description = REALM), ("char_id" = u32, Path, description = "Character id"), PoseQuery),
    responses((status = OK, content_type = "image/png", body = Vec<u8>, description = "PNG, 150×180 (walking: animated)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "`pose_invalid`"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found or not yours, or `preview_off`"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database or `preview_unavailable` (renderer)")))]
pub async fn look(
    State(st): State<AppState>,
    auth: Authed,
    Path((realm_id, char_id)): Path<(String, u32)>,
    Query(q): Query<PoseQuery>,
) -> ApiResult<axum::response::Response> {
    let pose = pose(q.dir, q.pose.as_deref())?;
    let (_, pools) = realm(&st, &realm_id)?;
    let owned = owned(&st, &auth, &realm_id).await?;
    let ids: Vec<u32> = owned.iter().map(|o| o.0).collect();
    let look = ch::look(&pools.read, Some(&ids), char_id)
        .await
        .map_err(|e| unavailable(&realm_id, e))?
        .ok_or_else(ApiError::not_found)?;
    let png = crate::preview::picture(&st, &look, pose)
        .await
        .map_err(preview_error)?;
    Ok(png_response(png, false))
}

/// The picture of a public profile (only if its owner made the profile public).
#[utoipa::path(operation_id = "character_profile_look", get, path = "/realms/{realm}/profiles/{name}/look", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), ("name" = String, Path, description = "Character name"), PoseQuery),
    responses((status = OK, content_type = "image/png", body = Vec<u8>, description = "PNG, 150×180 (walking: animated)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "`pose_invalid`"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "No such character, private, or `preview_off`"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database or `preview_unavailable` (renderer)")))]
pub async fn profile_look(
    State(st): State<AppState>,
    Path((realm_id, name)): Path<(String, String)>,
    Query(q): Query<PoseQuery>,
) -> ApiResult<axum::response::Response> {
    let pose = pose(q.dir, q.pose.as_deref())?;
    let (_, pools) = realm(&st, &realm_id)?;
    if name.is_empty() || name.chars().count() > 30 {
        return Err(ApiError::not_found());
    }
    let (c, _, _) = ch::by_name(&pools.read, &name)
        .await
        .map_err(|e| unavailable(&realm_id, e))?
        .ok_or_else(ApiError::not_found)?;
    profiles::visible(&st.pg, &realm_id, c.char_id, c.account_id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let look = ch::look(&pools.read, None, c.char_id)
        .await
        .map_err(|e| unavailable(&realm_id, e))?
        .ok_or_else(ApiError::not_found)?;
    let png = crate::preview::picture(&st, &look, pose)
        .await
        .map_err(preview_error)?;
    Ok(png_response(png, true))
}
