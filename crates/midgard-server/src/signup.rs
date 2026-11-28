//! Master accounts: the sign-up rules shared by every way to sign up (form, provider, link).
//!
//! - Addresses of throw-away mail services are refused ([`check_signup_email`]).
//! - The user name is the login name of the master account and the name of its game accounts. It must be free in
//!   MidgardCP and in every realm that gets a game account ([`check_username`]).
//! - The game accounts (same name, same password unless a separate game password is given) are made once the e-mail
//!   address is confirmed ([`after_verification`]). Until then the password waits sealed with the server key in
//!   `account.signup_secret`, so an unconfirmed address never creates a game account.

use std::collections::HashSet;
use std::sync::LazyLock;

use midgard_core::config::SecurityConfig;
use midgard_rathena::accounts as game;
use midgard_store::accounts;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::api::{ApiError, ApiResult};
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

/// Checks the format of the master account name and that it is free everywhere. Returns the name as typed (trimmed).
pub async fn check_username(st: &AppState, name: &str) -> ApiResult<String> {
    let name = name.trim();
    game::check_userid(name).map_err(|_| ApiError::bad("username_invalid"))?;
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(name)) {
        return Err(ApiError::bad("username_reserved"));
    }
    if accounts::username_taken(&st.pg, name).await? {
        return Err(ApiError::conflict("username_taken"));
    }
    for cfg in provisioned_realms(st) {
        let Some(pools) = st.api.realms.get(&cfg.id) else {
            continue;
        };
        if game::userid_exists(&pools.read, name).await? {
            return Err(ApiError::conflict("username_taken"));
        }
    }
    Ok(name.to_owned())
}

#[derive(Serialize, Deserialize)]
struct GameSecret {
    password: String,
    sex: char,
}

/// Validates the game password and gender and seals them for later. `None` if no realm makes a game account.
/// Without a separate game password the master password is used and must fit the game's limits (6–23 printable ASCII).
pub fn prepare(
    st: &AppState,
    master_password: &str,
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
    let separate = game_password.filter(|p| !p.is_empty());
    let password = separate.unwrap_or(master_password);
    game::check_password(password).map_err(|_| {
        ApiError::bad(if separate.is_some() {
            "game_password_invalid"
        } else {
            "game_password_required"
        })
    })?;
    let sealed = seal(
        st,
        SECRET_LABEL,
        &GameSecret {
            password: password.to_owned(),
            sex,
        },
    );
    Ok(Some(sealed.into_bytes()))
}

/// Makes the game accounts of a master account (one per realm) and links them. A realm that fails (read-only, name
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
    for cfg in provisioned_realms(st) {
        let Some(write) = st.api.realms.get(&cfg.id).and_then(|p| p.write.as_ref()) else {
            tracing::warn!(realm = %cfg.id, "realm is read-only: no game account made at sign-up");
            continue;
        };
        match game::create(
            write,
            cfg.password_scheme,
            username,
            &secret.password,
            secret.sex,
            email,
        )
        .await
        {
            Ok(id) => {
                match accounts::add_link(&st.pg, account_id, &cfg.id, id as i32, username, true)
                    .await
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
                    json!({ "userid": username, "via": "signup" }),
                )
                .await;
            }
            Err(e) => {
                tracing::warn!(realm = %cfg.id, error = %e, "game account not made at sign-up")
            }
        }
    }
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
}
