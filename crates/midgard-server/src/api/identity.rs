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
use super::{
    ApiError, ApiResult, Authed, ClientIp, Limits, Problem, check_display_name, check_email, locale,
};
use crate::app::AppState;
use crate::oauth::{self, PENDING_COOKIE, PENDING_LABEL, Pending};

const ERR: &str = "application/problem+json";

#[derive(Serialize, ToSchema)]
pub struct AuthOptions {
    /// Providers to show as buttons: `discord`, `google`, `apple`, `steam`.
    providers: Vec<String>,
    /// Sign-in and sign-up with a link (and code) by e-mail.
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
    /// Suggested display name from the provider.
    name: Option<String>,
}

/// The sign-up that waits for an e-mail address (after Steam), if any.
#[utoipa::path(get, path = "/auth/oauth/pending", tag = "auth", operation_id = "oauth_pending",
    responses((status = OK, body = PendingView, description = "Waiting"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Nothing waiting (or expired)")))]
pub async fn pending(State(st): State<AppState>, jar: CookieJar) -> ApiResult<Json<PendingView>> {
    let p = read_pending(&st, &jar).ok_or_else(ApiError::not_found)?;
    Ok(Json(PendingView {
        provider: p.provider,
        name: p.name,
    }))
}

fn read_pending(st: &AppState, jar: &CookieJar) -> Option<Pending> {
    let v = jar.get(PENDING_COOKIE)?.value().to_owned();
    oauth::unseal::<Pending>(st, PENDING_LABEL, &v).filter(|p| p.exp >= oauth::now())
}

#[derive(Deserialize, ToSchema)]
pub struct CompleteBody {
    email: String,
    display_name: String,
    #[serde(default)]
    locale: Option<String>,
}

/// Finishes a sign-up after a provider without a (confirmed) e-mail address, such as Steam: mails a link and code to
/// the address; the account is made when one of them is used, with the provider linked only if that happens in this
/// browser (a cookie set here). Always 202: an address with an account gets a sign-in mail instead, and nothing
/// is linked to it.
#[utoipa::path(post, path = "/auth/oauth/complete", tag = "auth", operation_id = "oauth_complete", request_body = CompleteBody,
    responses((status = ACCEPTED, description = "Mail sent (finish with `/auth/magic` or `/auth/login-code`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Nothing waiting (or expired)"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`registration_closed`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`email_invalid`, `display_name_invalid`"),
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
    let email = check_email(&b.email)?.to_ascii_lowercase();
    let name = check_display_name(&b.display_name)?;
    let jar = jar.remove(oauth::removal(PENDING_COOKIE, "/"));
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
            locale(b.locale.as_deref()),
            Some((&p.provider, &p.subject, &bind_hash)),
        )
        .await?;
    }
    Ok((jar, StatusCode::ACCEPTED).into_response())
}
