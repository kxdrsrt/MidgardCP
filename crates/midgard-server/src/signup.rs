//! Master accounts: the sign-up rules shared by every way to sign up (form, provider, link).
//!
//! - Addresses of throw-away mail services are refused ([`check_signup_email`]).
//! - The user name is the login name of the master account (also the forum name). It may hold spaces and a few
//!   symbols ([`valid_master_name`]) and must be free in MidgardCP ([`check_username`]).
//! - The game accounts get the same name and password unless a separate game name or password is given (the game
//!   client takes only `A-Z a-z 0-9 _` for the name and printable ASCII without spaces for the password). The name
//!   must be free in every realm that gets a game account ([`prepare`]). They are made once the e-mail address is
//!   confirmed ([`after_verification`]). Until then the password waits sealed with the server key in
//!   `account.signup_secret`, so an unconfirmed address never creates a game account.

use std::collections::HashSet;
use std::sync::LazyLock;

use midgard_core::config::SecurityConfig;
use midgard_rathena::accounts as game;
use midgard_store::accounts;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::api::{ApiError, ApiResult, Limits};
use crate::app::AppState;
use crate::oauth::{seal, unseal};

const SECRET_LABEL: &str = "signup-secret";

/// Names nobody may take: they look like staff, the server or the system.
const RESERVED: &[&str] = &[
    "admin",
    "administrator",
    "root",
    "system",
    "server",
    "support",
    "staff",
    "moderator",
    "gamemaster",
    "master",
    "owner",
    "official",
    "midgard",
    "midgardcp",
    "noreply",
    "postmaster",
];

static DISPOSABLE: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    include_str!("../data/disposable_domains.txt")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
});

/// The part after the last `@`, lowercase, without a trailing dot.
fn domain_of(email: &str) -> Option<String> {
    let (_, d) = email.rsplit_once('@')?;
    let d = d.trim().trim_end_matches('.').to_ascii_lowercase();
    (!d.is_empty()).then_some(d)
}

/// `true` if the domain or one of its parents (not the bare top-level domain) satisfies `hit`.
fn domain_matches(domain: &str, hit: impl Fn(&str) -> bool) -> bool {
    let mut d = domain;
    loop {
        if hit(d) {
            return true;
        }
        match d.split_once('.') {
            Some((_, rest)) if rest.contains('.') => d = rest,
            _ => return false,
        }
    }
}

fn listed(list: &[String], d: &str) -> bool {
    list.iter().any(|x| x.trim().eq_ignore_ascii_case(d))
}

/// `true` for an address that the configuration refuses at sign-up.
pub fn is_blocked_address(sec: &SecurityConfig, email: &str) -> bool {
    let Some(domain) = domain_of(email) else {
        return false;
    };
    if domain_matches(&domain, |d| listed(&sec.email_domain_allow, d)) {
        return false;
    }
    domain_matches(&domain, |d| listed(&sec.email_domain_block, d))
        || (sec.block_disposable_email && domain_matches(&domain, |d| DISPOSABLE.contains(d)))
}

/// Refuses addresses of throw-away mail services (and the configured block list).
pub fn check_signup_email(st: &AppState, email: &str) -> ApiResult<()> {
    if is_blocked_address(&st.api.config.security, email) {
        return Err(ApiError::bad("email_disposable"));
    }
    Ok(())
}

/// Realms that get a game account with the master account's name.
fn provisioned_realms(st: &AppState) -> impl Iterator<Item = &midgard_core::RealmConfig> {
    st.api
        .config
        .realms
        .iter()
        .filter(|r| r.enabled && r.signup_game_account)
}

/// Letters of the Latin-1 supplement and Latin Extended-A/B (ä, é, ñ, ø …): fine in a display name, and too few and
/// too familiar to be a way to impersonate someone, unlike Cyrillic or Greek look-alikes.
fn is_latin_letter(c: char) -> bool {
    matches!(c, '\u{C0}'..='\u{24F}') && c.is_alphabetic()
}

/// The master account name: 3–30 characters, letters (also accented Latin ones), digits, single spaces inside, and
/// `_ . -`. No `@`, so a name can never be mistaken for an e-mail address at sign-in.
pub fn valid_master_name(name: &str) -> bool {
    (3..=30).contains(&name.chars().count())
        && name == name.trim()
        && !name.contains("  ")
        && name.chars().any(char::is_alphanumeric)
        && name.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '-') || is_latin_letter(c)
        })
}

fn is_reserved(name: &str) -> bool {
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(name))
}

/// Checks the format of the master account name and that no master account has it. Returns the name as typed (trimmed).
pub async fn check_username(st: &AppState, name: &str) -> ApiResult<String> {
    let name = name.trim();
    if !valid_master_name(name) {
        return Err(ApiError::bad("username_invalid"));
    }
    if is_reserved(name) {
        return Err(ApiError::bad("username_reserved"));
    }
    if accounts::username_taken(&st.pg, name).await? {
        return Err(ApiError::conflict("username_taken"));
    }
    Ok(name.to_owned())
}

#[derive(Serialize, Deserialize)]
struct GameSecret {
    /// Name of the game accounts; empty in data sealed before game names existed (then the master name).
    #[serde(default)]
    userid: String,
    password: String,
    sex: char,
    /// Realms where the game account existed already and the password proved it is the person's: linked, not made.
    #[serde(default)]
    claims: Vec<String>,
}

/// Validates the game name, game password and gender and seals them for later. `None` if no realm makes a game
/// account. Without a separate game name or password the master's are used and must fit the game's limits.
pub async fn prepare(
    st: &AppState,
    master_name: &str,
    master_password: &str,
    game_username: Option<&str>,
    game_password: Option<&str>,
    sex: Option<&str>,
) -> ApiResult<Option<Vec<u8>>> {
    if provisioned_realms(st).next().is_none() {
        return Ok(None);
    }
    let sex = match sex.map(str::trim) {
        None | Some("") | Some("M") | Some("m") => 'M',
        Some("F") | Some("f") => 'F',
        Some(_) => return Err(ApiError::bad("sex_invalid")),
    };

    let own_name = game_username.map(str::trim).filter(|n| !n.is_empty());
    let userid = own_name.unwrap_or(master_name);
    game::check_userid(userid).map_err(|_| {
        ApiError::bad(if own_name.is_some() {
            "game_username_invalid"
        } else {
            "game_username_required"
        })
    })?;
    if is_reserved(userid) {
        return Err(ApiError::bad("username_reserved"));
    }
    // Another sign-up that waits for its confirmation holds the name: the game account would go to whoever confirms
    // first, and the other person would be left without one.
    for sealed in accounts::pending_signup_secrets(&st.pg).await? {
        let held = std::str::from_utf8(&sealed)
            .ok()
            .and_then(|s| unseal::<GameSecret>(st, SECRET_LABEL, s));
        if held.is_some_and(|h| h.userid.eq_ignore_ascii_case(userid)) {
            return Err(ApiError::conflict(if own_name.is_some() {
                "game_username_taken"
            } else {
                "username_taken"
            }));
        }
    }
    // A name that exists as a game account (made before the master account, e.g. by hand) can be taken over by the
    // person who knows its game password: the game account is linked, not made.
    let password = game_password
        .filter(|p| !p.is_empty())
        .unwrap_or(master_password);
    let mut claims = Vec::new();
    let mut to_make = false;
    for cfg in provisioned_realms(st) {
        let Some(pools) = st.api.realms.get(&cfg.id) else {
            continue;
        };
        let exists = match game::userid_exists(&pools.read, userid).await {
            Ok(found) => found,
            Err(e) => {
                // A realm whose database is down (a game server deploy) must not block everybody's sign-up: its game
                // account is made when the address is confirmed, and `retry_waiting` repeats that until the realm is back.
                tracing::warn!(realm = %cfg.id, error = %e, "name not checked at sign-up: realm not reachable");
                to_make = true;
                continue;
            }
        };
        if !exists {
            to_make = true;
            continue;
        }
        Limits::check(
            &st.api.limits.link_account,
            format!("link-name:{}:{}", cfg.id, userid.to_ascii_lowercase()),
        )?;
        let taken = || {
            ApiError::conflict(if own_name.is_some() {
                "game_username_taken"
            } else {
                "username_taken"
            })
        };
        let Some((id, _)) = game::check_login(&pools.read, cfg.password_scheme, userid, password)
            .await
            .map_err(|_| taken())?
        else {
            return Err(taken());
        };
        if accounts::game_account_linked(&st.pg, &cfg.id, id as i32).await? {
            return Err(taken());
        }
        claims.push(cfg.id.clone());
    }

    let own_password = game_password.filter(|p| !p.is_empty());
    if to_make {
        game::check_password(password).map_err(|_| {
            ApiError::bad(if own_password.is_some() {
                "game_password_invalid"
            } else {
                "game_password_required"
            })
        })?;
    }
    let sealed = seal(
        st,
        SECRET_LABEL,
        &GameSecret {
            userid: userid.to_owned(),
            password: password.to_owned(),
            sex,
            claims,
        },
    );
    Ok(Some(sealed.into_bytes()))
}

/// Makes the game accounts of a master account (one per realm) and links them. `username` is the master name, used
/// as game name only for data sealed before game names existed. A realm that fails (read-only, name
/// taken meanwhile) is logged and skipped: the player can create the account by hand.
pub async fn provision(
    st: &AppState,
    account_id: Uuid,
    username: &str,
    email: &str,
    sealed: &[u8],
) {
    let Some(secret) = std::str::from_utf8(sealed)
        .ok()
        .and_then(|s| unseal::<GameSecret>(st, SECRET_LABEL, s))
    else {
        tracing::warn!(%account_id, "sealed game-account data unreadable");
        return;
    };
    let userid = if secret.userid.is_empty() {
        username
    } else {
        secret.userid.as_str()
    };
    let master_no = accounts::by_id(&st.pg, account_id)
        .await
        .ok()
        .flatten()
        .map(|a| a.master_no);
    let mut unreachable = false;
    for cfg in provisioned_realms(st) {
        // A pass that was repeated after a realm could not be reached must not make a second account elsewhere
        if accounts::links(&st.pg, account_id, &cfg.id)
            .await
            .is_ok_and(|l| !l.is_empty())
        {
            continue;
        }
        if secret.claims.contains(&cfg.id) {
            unreachable |= claim(st, account_id, cfg, &secret, userid).await;
            continue;
        }
        let Some(write) = st.api.realms.get(&cfg.id).and_then(|p| p.write.as_ref()) else {
            tracing::warn!(realm = %cfg.id, "realm is read-only: no game account made at sign-up");
            continue;
        };
        match game::create(
            write,
            cfg.password_scheme,
            userid,
            &secret.password,
            secret.sex,
            email,
            reserved_id(st, account_id, master_no, &cfg.id).await,
        )
        .await
        {
            Ok(id) => {
                match accounts::add_link(&st.pg, account_id, &cfg.id, id as i32, userid, true).await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        tracing::error!(realm = %cfg.id, game_account = id, "new game account already linked")
                    }
                    Err(e) => {
                        tracing::error!(realm = %cfg.id, error = %e, "linking the new game account failed")
                    }
                }
                let _ = accounts::audit(
                    &st.pg,
                    Some(account_id),
                    "game_account.created",
                    Some(&id.to_string()),
                    Some(&cfg.id),
                    None,
                    json!({ "userid": userid, "via": "signup" }),
                )
                .await;
            }
            Err(e) => {
                unreachable |= matches!(e, midgard_rathena::accounts::GameAccountError::Db(_));
                tracing::warn!(realm = %cfg.id, error = %e, "game account not made at sign-up")
            }
        }
    }
    if unreachable {
        // The realm's database was down (a game server deploy, say): the pass is repeated, see `retry_waiting`
        if let Err(e) = accounts::keep_signup_secret(&st.pg, account_id, sealed).await {
            tracing::error!(%account_id, error = %e, "keeping the game-account data for a retry failed");
        }
    }
    crate::api::admin::sync_role_groups(st, account_id, false, None).await;
}

/// The id the next game account of this master account gets in a realm: the lowest free one of its block of three
/// (see `midgard_core::ids`); `None` without a number or when all three are used (then an ordinary id is taken).
pub async fn reserved_id(
    st: &AppState,
    account_id: Uuid,
    master_no: Option<i64>,
    realm_id: &str,
) -> Option<u32> {
    let used: Vec<i64> = accounts::links(&st.pg, account_id, realm_id)
        .await
        .ok()?
        .iter()
        .map(|l| i64::from(l.game_account_id))
        .collect();
    midgard_core::ids::next_free(
        st.api.config.security.game_account_id_base,
        master_no?,
        &used,
    )
}

/// Links the game account that existed before the master account. The password is checked again: it may have changed
/// while the e-mail address waited for its confirmation. `true` if the realm's database could not be reached.
async fn claim(
    st: &AppState,
    account_id: Uuid,
    cfg: &midgard_core::RealmConfig,
    secret: &GameSecret,
    userid: &str,
) -> bool {
    let Some(pools) = st.api.realms.get(&cfg.id) else {
        return false;
    };
    let found = game::check_login(&pools.read, cfg.password_scheme, userid, &secret.password).await;
    if matches!(
        found,
        Err(midgard_rathena::accounts::GameAccountError::Db(_))
    ) {
        tracing::warn!(realm = %cfg.id, "game account to link at sign-up: realm not reachable");
        return true;
    }
    let Ok(Some((id, name))) = found else {
        tracing::warn!(realm = %cfg.id, "game account to link at sign-up: password no longer matches");
        return false;
    };
    match accounts::add_link(&st.pg, account_id, &cfg.id, id as i32, &name, false).await {
        Ok(true) => {
            let _ = accounts::audit(
                &st.pg,
                Some(account_id),
                "game_account.linked",
                Some(&id.to_string()),
                Some(&cfg.id),
                None,
                json!({ "userid": name, "via": "signup" }),
            )
            .await;
        }
        Ok(false) => tracing::warn!(realm = %cfg.id, "game account already linked"),
        Err(e) => tracing::error!(realm = %cfg.id, error = %e, "linking the game account failed"),
    }
    false
}

/// Every few minutes: deletes sign-ups whose address nobody confirmed (`security.unverified_account_days`, hourly), so
/// a name or an address cannot be held for ever by someone who never meant to play, and finishes the game accounts of
/// confirmed sign-ups that a realm could not take because its database was down.
pub fn spawn_jobs(st: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(300));
        let mut round = 0u32;
        loop {
            tick.tick().await;
            retry_waiting(&st).await;
            if round.is_multiple_of(12) {
                let n = purge_unverified(&st).await;
                if n > 0 {
                    tracing::info!(n, "deleted sign-ups with an unconfirmed address");
                }
            }
            round = round.wrapping_add(1);
        }
    });
}

/// Days a confirmed sign-up keeps trying to get its game accounts (the sealed password is deleted after that).
const WAITING_DAYS: i32 = 3;

/// One pass of the retry: makes the game accounts that were left over because a realm could not be reached.
pub async fn retry_waiting(st: &AppState) {
    let Ok((ids, gave_up)) = accounts::waiting_for_game_accounts(&st.pg, WAITING_DAYS).await else {
        return;
    };
    if gave_up > 0 {
        tracing::warn!(
            n = gave_up,
            "gave up making game accounts for sign-ups older than {WAITING_DAYS} days"
        );
    }
    for id in ids {
        after_verification(st, id).await;
    }
}

/// One pass of [`spawn_jobs`]; returns how many accounts it deleted.
pub async fn purge_unverified(st: &AppState) -> usize {
    let days = st.api.config.security.unverified_account_days;
    if days == 0 {
        return 0;
    }
    let Ok(stale) =
        accounts::stale_unverified(&st.pg, i32::try_from(days).unwrap_or(i32::MAX)).await
    else {
        return 0;
    };
    let mut done = 0;
    for (id, avatar) in stale {
        if !matches!(
            midgard_store::privacy::delete(&st.pg, id).await,
            Ok(midgard_store::privacy::Deleted::Done(_))
        ) {
            continue;
        }
        crate::api::avatar::remove(st, avatar.as_deref()).await;
        let _ = accounts::audit(
            &st.pg,
            Some(id),
            "account.purged_unverified",
            Some(&id.to_string()),
            None,
            None,
            json!({ "days": days }),
        )
        .await;
        done += 1;
    }
    done
}

/// Call when an address has just been confirmed: makes the game accounts that wait for it.
pub async fn after_verification(st: &AppState, account_id: Uuid) {
    let Ok(Some(sealed)) = accounts::take_signup_secret(&st.pg, account_id).await else {
        return;
    };
    let Ok(Some(account)) = accounts::by_id(&st.pg, account_id).await else {
        return;
    };
    if let Some(username) = account.username.as_deref() {
        provision(st, account_id, username, &account.email, &sealed).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sec() -> SecurityConfig {
        SecurityConfig::default()
    }

    #[test]
    fn disposable_services_are_refused() {
        for e in [
            "a@mail.tm",
            "a@emailondeck.com",
            "a@trashmail.com",
            "a@tempmail.com",
            "a@temp-mail.org",
            "a@Mailinator.COM",
            "a@sub.mailinator.com",
            "a@mailinator.com.",
        ] {
            assert!(is_blocked_address(&sec(), e), "{e}");
        }
        for e in ["a@gmail.com", "a@pm.me", "a@example.org", "nope", "a@com"] {
            assert!(!is_blocked_address(&sec(), e), "{e}");
        }
    }

    #[test]
    fn configuration_can_widen_and_narrow_the_list() {
        let mut c = sec();
        c.email_domain_block = vec!["spam.example".into()];
        assert!(is_blocked_address(&c, "a@spam.example"));
        assert!(is_blocked_address(&c, "a@x.spam.example"));
        c.email_domain_allow = vec!["mail.tm".into()];
        assert!(!is_blocked_address(&c, "a@mail.tm"));
        assert!(!is_blocked_address(&c, "a@sub.mail.tm"));
        c.block_disposable_email = false;
        c.email_domain_allow.clear();
        assert!(!is_blocked_address(&c, "a@mail.tm"));
        assert!(is_blocked_address(&c, "a@spam.example"));
    }

    #[test]
    fn master_names_may_have_spaces_and_a_few_symbols() {
        for n in [
            "Mave",
            "Ana Maria",
            "Müller",
            "René_1",
            "a.b-c",
            "Kai 99",
            "abc",
        ] {
            assert!(valid_master_name(n), "{n}");
        }
        for n in [
            "ab",
            " Mave",
            "Mave ",
            "Ma  ve",
            "a@b.de",
            "Mave!",
            "Иван",
            "Ａdmin",
            "___",
            &"x".repeat(31),
            "tab\tname",
        ] {
            assert!(!valid_master_name(n), "{n}");
        }
    }
}
