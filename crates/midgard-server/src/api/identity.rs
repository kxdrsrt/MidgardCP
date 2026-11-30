//! Sign-in accounts from other providers as seen by the API: which providers are on, the linked ones, unlinking, and
//! finishing a sign-up that needs an e-mail address (Steam). The redirects themselves are in `crate::oauth`.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_extra::extract::cookie::CookieJar;
use midgard_store::{accounts, identity};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::rfc3339;
use super::auth::mail_allowed;
use super::{ApiError, ApiResult, Authed, ClientIp, Limits, Problem, check_email, locale};
use crate::app::AppState;
use crate::oauth::{self, PENDING_COOKIE, PENDING_LABEL, Pending};

const ERR: &str = "application/problem+json";

#[derive(Serialize, ToSchema)]
pub struct AuthOptions {
    /// Providers to show as buttons: `discord`, `google`, `apple`, `steam`.
    providers: Vec<String>,
    /// Sign-in with a link (and code) by e-mail (a sign-up always asks for a user name and a password).
    email_link: bool,
    /// New accounts can be made.
    registration: bool,
    /// Sign-in with a passkey (needs an https address with a domain).
    passkeys: bool,
}

/// What the sign-in and sign-up pages offer.
#[utoipa::path(get, path = "/auth/options", tag = "auth", operation_id = "auth_options",
    responses((status = OK, body = AuthOptions, description = "Success")))]
pub async fn options(State(st): State<AppState>) -> Json<AuthOptions> {
    Json(AuthOptions {
        providers: oauth::enabled(&st).into_iter().map(str::to_owned).collect(),
        email_link: st.api.config.security.login_by_email_code,
        registration: st.api.config.security.open_registration,
        passkeys: super::passkeys::rp(&st).is_some(),
    })
}

#[derive(Serialize, ToSchema)]
pub struct IdentityView {
    provider: String,
    /// What the provider called the person at the last sign-in.
    display_name: Option<String>,
    email: Option<String>,
    created_at: String,
    last_used_at: String,
}

/// Your linked sign-in accounts.
#[utoipa::path(get, path = "/me/identities", tag = "account", operation_id = "identities",
    responses((status = OK, body = Vec<IdentityView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in")))]
pub async fn list(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<Vec<IdentityView>>> {
    Ok(Json(
        identity::list(&st.pg, auth.account.id)
            .await?
            .into_iter()
            .map(|i| IdentityView {
                provider: i.provider,
                display_name: i.display_name,
                email: i.email,
                created_at: rfc3339(i.created_at),
                last_used_at: rfc3339(i.last_used_at),
            })
            .collect(),
    ))
}

/// Unlinks a sign-in account (needs a fresh confirmation; never the last way to sign in).
#[utoipa::path(delete, path = "/me/identities/{provider}", tag = "account", operation_id = "identity_unlink",
    params(("provider" = String, Path, description = "`discord`, `google`, `apple` or `steam`")),
    responses((status = NO_CONTENT, description = "Unlinked"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`reauth_required`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not linked"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`last_sign_in` (no password, no other linked account and no sign-in by e-mail)")))]
pub async fn unlink(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Path(provider): Path<String>,
) -> ApiResult<StatusCode> {
    super::auth::require_reauth(&auth)?;
    match identity::unlink(
        &st.pg,
        auth.account.id,
        &provider,
        st.api.config.security.login_by_email_code,
    )
    .await?
    {
        identity::Unlinked::Done => {
            accounts::audit(
                &st.pg,
                Some(auth.account.id),
                "account.identity_unlinked",
                Some(&auth.account.id.to_string()),
                None,
                ip.0,
                json!({ "provider": provider }),
            )
            .await?;
            if provider == "discord" {
                super::donor_roles::nudge(&st);
            }
            Ok(StatusCode::NO_CONTENT)
        }
        identity::Unlinked::NotLinked => Err(ApiError::not_found()),
        identity::Unlinked::LastSignIn => Err(ApiError::conflict("last_sign_in")),
    }
}

#[derive(Serialize, ToSchema)]
pub struct PendingView {
    provider: String,
    /// Suggested user name from the provider's name (letters, digits and `_`, at least 4); may be missing.
    suggested_username: Option<String>,
    /// The provider's confirmed address: the sign-up asks for none and needs no mail. Missing (Steam, unconfirmed): the
    /// sign-up asks for an address and mails a link.
    email: Option<String>,
    /// The provider's profile picture as a `data:` URL, ready to be sent back as `avatar`; missing if it has none (or
    /// it could not be fetched).
    picture: Option<String>,
}

/// A name from the provider turned into a user name, if one results.
fn suggest_username(name: Option<&str>) -> Option<String> {
    let s = name?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '.' | '-'))
        .take(30)
        .collect::<String>();
    let s = s.trim().to_owned();
    crate::signup::valid_master_name(&s).then_some(s)
}

/// The sign-up that waits for a user name and password (every new person coming from a provider), if any.
#[utoipa::path(get, path = "/auth/oauth/pending", tag = "auth", operation_id = "oauth_pending",
    responses((status = OK, body = PendingView, description = "Waiting"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Nothing waiting (or expired)")))]
pub async fn pending(State(st): State<AppState>, jar: CookieJar) -> ApiResult<Json<PendingView>> {
    let p = read_pending(&st, &jar).ok_or_else(ApiError::not_found)?;
    let picture = match p.picture.as_deref() {
        Some(url) => super::avatar::fetch_as_data_url(&st, url).await,
        None => None,
    };
    Ok(Json(PendingView {
        suggested_username: suggest_username(p.name.as_deref()),
        provider: p.provider,
        email: p.email,
        picture,
    }))
}

fn read_pending(st: &AppState, jar: &CookieJar) -> Option<Pending> {
    let v = jar.get(PENDING_COOKIE)?.value().to_owned();
    oauth::unseal::<Pending>(st, PENDING_LABEL, &v).filter(|p| p.exp >= oauth::now())
}

#[derive(Deserialize, ToSchema)]
pub struct CompleteBody {
    /// Needed only if the provider gave no confirmed address.
    #[serde(default)]
    email: Option<String>,
    username: String,
    password: String,
    #[serde(default)]
    sex: Option<String>,
    #[serde(default)]
    game_username: Option<String>,
    #[serde(default)]
    game_password: Option<String>,
    /// Profile picture, base64 or `data:` URL; optional.
    #[serde(default)]
    avatar: Option<String>,
    #[serde(default)]
    locale: Option<String>,
}

/// Finishes a sign-up that came from a provider: the person chooses the master account's user name and password.
/// With a confirmed provider address the account is made at once and the person is signed in (200, session). Without
/// one (Steam) a link and code go to the address given; the account is made when one is used, with the provider linked
/// only if that happens in this browser (a cookie set here) and answered 202.
#[utoipa::path(post, path = "/auth/oauth/complete", tag = "auth", operation_id = "oauth_complete", request_body = CompleteBody,
    responses((status = OK, body = super::auth::SessionView, description = "Account made, signed in"),
        (status = ACCEPTED, description = "Mail sent (finish with `/auth/magic` or `/auth/login-code`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Nothing waiting (or expired)"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`registration_closed`"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`username_taken`, `account_exists`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`email_invalid`, `email_disposable`, `username_invalid`, `username_reserved`, `game_username_required`, `game_password_required`, … or a password policy code"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = ERR, description = "Rate limit")))]
pub async fn complete(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    Json(b): Json<CompleteBody>,
) -> ApiResult<axum::response::Response> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let p = read_pending(&st, &jar).ok_or_else(ApiError::not_found)?;
    if !st.api.config.security.open_registration {
        return Err(ApiError::forbidden("registration_closed"));
    }
    let name = crate::signup::check_username(&st, &b.username).await?;
    midgard_core::password::check_policy(&b.password).map_err(ApiError::bad)?;
    let secret = crate::signup::prepare(
        &st,
        &name,
        &b.password,
        b.game_username.as_deref(),
        b.game_password.as_deref(),
        b.sex.as_deref(),
    )
    .await?;
    let picture = super::avatar::prepare(b.avatar.as_deref())?;
    let loc = locale(b.locale.as_deref());
    let hash = midgard_core::password::hash(&b.password);
    let jar = jar.remove(oauth::removal(PENDING_COOKIE, "/"));

    if let Some(email) = p.email.as_deref() {
        crate::signup::check_signup_email(&st, email)?;
        if accounts::by_email(&st.pg, email).await?.is_some() {
            return Err(ApiError::conflict("account_exists"));
        }
        let id = identity::create_account(
            &st.pg,
            email,
            true,
            &name,
            loc,
            &p.provider,
            &p.subject,
            p.provider_email.as_deref(),
            Some((&name, &hash)),
        )
        .await?
        .ok_or_else(|| ApiError::conflict("account_exists"))?;
        if let Some(sealed) = secret.as_deref() {
            crate::signup::provision(&st, id, &name, email, sealed).await;
        }
        if let Some(p) = picture {
            let _ = super::avatar::save(&st, id, p).await;
        }
        super::auth::audit_bg(
            &st,
            Some(id),
            "account.registered",
            ip,
            json!({ "via": p.provider }),
        );
        oauth::notify_registration(&st, id, &name);
        let account = super::auth::reload(&st, id).await?;
        let (jar, body) = super::auth::start_session(&st, jar, &account, true, ip).await?;
        return Ok((jar, body).into_response());
    }

    let email = check_email(b.email.as_deref().unwrap_or(""))?.to_ascii_lowercase();
    crate::signup::check_signup_email(&st, &email)?;
    // The provider is linked only where the link or code is used in this browser (finish_signup).
    let (bind, bind_hash) = super::auth::new_signup_bind(&st);
    let jar = jar.add(oauth::cookie(
        &st,
        super::auth::SIGNUP_BIND_COOKIE,
        bind,
        "/",
        u64::from(super::auth::CODE_MINUTES.unsigned_abs()) * 60,
        false,
    ));
    if mail_allowed(&st, &email, &ip) {
        super::auth::signup_by_mail(
            &st,
            &email,
            &name,
            loc,
            Some((&p.provider, &p.subject, &bind_hash)),
            Some(midgard_store::login_code::SignupMaster {
                username: &name,
                password_hash: &hash,
                secret: secret.as_deref(),
            }),
        )
        .await?;
    }
    Ok((jar, StatusCode::ACCEPTED).into_response())
}
