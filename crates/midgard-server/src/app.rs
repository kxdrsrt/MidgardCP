use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use midgard_rathena::RealmPools;
use serde::Serialize;
use sqlx::PgPool;
use tower_http::trace::TraceLayer;

#[derive(Clone)]
pub struct AppState {
    pub pg: PgPool,
    pub realms: Arc<Vec<RealmPools>>,
    pub api: Arc<crate::api::ApiShared>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/theme.css", get(crate::api::theme::stylesheet))
        .route("/media/{kind}/{file}", get(crate::assets::serve))
        .route("/media/emblem/{realm}/{file}", get(crate::assets::emblem))
        .route("/sso/authorize", get(crate::sso::authorize))
        .route("/sso/token", axum::routing::post(crate::sso::token))
        .route("/sso/userinfo", get(crate::sso::userinfo))
        .route("/sso/signup", get(crate::sso::signup))
        .route("/sso/go", get(crate::sso::go))
        .route("/sso/avatar/{who}", get(crate::sso::avatar))
        .route("/sso/profile/{who}", get(crate::sso::profile))
        .route("/me", get(crate::sso::me))
        .route("/oauth/{provider}/start", get(crate::oauth::start))
        .route(
            "/oauth/{provider}/callback",
            get(crate::oauth::callback).post(crate::oauth::callback),
        )
        .route(
            "/hooks/vote/{site}/{secret}",
            get(crate::api::vote::hook).post(crate::api::vote::hook),
        )
        .route(
            crate::api::donations::HOOK_PATH,
            axum::routing::post(crate::api::donations::stripe_hook),
        )
        .route(
            crate::api::donations::PAYPAL_HOOK_PATH,
            axum::routing::post(crate::api::donations::paypal_hook),
        )
        .route(crate::launcher::PATH, get(crate::launcher::page))
        .route(crate::widgets::PATH, get(crate::widgets::page))
        .route(
            crate::mcp::HTTP_PATH,
            axum::routing::post(crate::mcp::http)
                .get(crate::mcp::http_other)
                .delete(crate::mcp::http_other),
        )
        .route(
            crate::api::donations::BTCPAY_HOOK_PATH,
            axum::routing::post(crate::api::donations::btcpay_hook),
        )
        .route(
            crate::api::donations::NOWPAYMENTS_HOOK_PATH,
            axum::routing::post(crate::api::donations::nowpayments_hook),
        )
        .nest("/api/v1", crate::api::router(state.clone()))
        .fallback(crate::spa::serve)
        .layer(axum::middleware::from_fn(run_to_completion))
        .layer(axum::middleware::map_response_with_state(
            state.clone(),
            security_headers,
        ))
        .layer(axum::middleware::from_fn_with_state(state.clone(), limits))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// 64 KiB per request body; only the banner, single pictures and the client asset upload may send more. Bodies are cut off at the
/// limit even without a `Content-Length` (chunked). Answers take at most 30 s, except the asset upload, which may
/// stream a few GiB over a slow line.
async fn limits(
    State(st): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let path = req.uri().path();
    let upload = path == crate::api::asset_upload::UPLOAD_PATH;
    let max = if path == crate::api::site::HERO_PATH {
        crate::api::site::HERO_MAX_BYTES
    } else if path.starts_with(crate::api::theme::UPLOAD_PREFIX) {
        crate::api::theme::UPLOAD_MAX_BYTES
    } else if path.starts_with(crate::api::asset_upload::CUSTOM_PATH) {
        crate::api::asset_upload::CUSTOM_MAX_BYTES
    } else if path == crate::api::tickets::ATTACHMENT_PATH {
        crate::api::tickets::ATTACHMENT_MAX_BYTES
    } else if path == crate::api::donations::HOOK_PATH
        || path == crate::api::donations::PAYPAL_HOOK_PATH
        || path == crate::api::donations::BTCPAY_HOOK_PATH
        || path == crate::api::donations::NOWPAYMENTS_HOOK_PATH
    {
        crate::api::donations::HOOK_MAX_BYTES
    } else if upload {
        usize::try_from(
            st.api
                .config
                .server
                .asset_upload_mb
                .saturating_mul(1024 * 1024),
        )
        .unwrap_or(usize::MAX)
    } else {
        64 * 1024
    };
    let declared = req
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > max) {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let (parts, body) = req.into_parts();
    if upload {
        // The handler counts the streamed bytes itself and answers 413.
        return next
            .run(axum::extract::Request::from_parts(parts, body))
            .await;
    }
    let body = axum::body::Body::new(http_body_util::Limited::new(body, max));
    let run = next.run(axum::extract::Request::from_parts(parts, body));
    match tokio::time::timeout(REQUEST_TIMEOUT, run).await {
        Ok(res) => res,
        Err(_) => StatusCode::REQUEST_TIMEOUT.into_response(),
    }
}

/// Runs the handler in its own task, so it finishes even when the client goes away or the request times out.
/// Without this, hyper drops the handler future mid-query: sqlx then may keep the MariaDB connection forever (its
/// release ping waits for an answer that never comes) and the realm pool shrinks with every such request; a delivery
/// would also stop between its steps (the reconciler would still clean that up, but later).
async fn run_to_completion(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    match tokio::spawn(next.run(req)).await {
        Ok(res) => res,
        Err(e) => {
            tracing::error!("request handler failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn security_headers(
    State(st): State<AppState>,
    mut res: axum::response::Response,
) -> axum::response::Response {
    let h = res.headers_mut();
    // A handler with its own policy decides about framing there (`frame-ancestors`); `X-Frame-Options` would only
    // contradict it in older browsers.
    let own_policy = h.contains_key(axum::http::header::CONTENT_SECURITY_POLICY);
    for (name, value) in crate::spa::security_headers(st.api.csp.clone()) {
        if own_policy && name == axum::http::header::X_FRAME_OPTIONS {
            continue;
        }
        h.entry(name).or_insert(value);
    }
    if st.api.secure_cookies() {
        // No `includeSubDomains`: the same domain may host plain-HTTP services (game patcher).
        h.entry(axum::http::header::STRICT_TRANSPORT_SECURITY)
            .or_insert(axum::http::HeaderValue::from_static("max-age=31536000"));
    }
    res
}

async fn healthz() -> &'static str {
    "ok"
}

#[derive(Serialize)]
struct Ready {
    ready: bool,
    postgres: &'static str,
    realms: Vec<RealmReady>,
}

#[derive(Serialize)]
struct RealmReady {
    id: String,
    status: &'static str,
}

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// Ready = Postgres answers. A realm that is down is reported but does not make the panel unready.
async fn readyz(State(state): State<AppState>) -> impl IntoResponse {
    let pg = tokio::time::timeout(CHECK_TIMEOUT, sqlx::query("SELECT 1").execute(&state.pg)).await;
    let pg_ok = matches!(pg, Ok(Ok(_)));
    let checks = state.realms.iter().cloned().map(|r| async move {
        let up = matches!(
            tokio::time::timeout(CHECK_TIMEOUT, r.ping()).await,
            Ok(Ok(()))
        );
        RealmReady {
            id: r.id.clone(),
            status: if up { "up" } else { "down" },
        }
    });
    let realms = futures_join(checks).await;
    let body = Ready {
        ready: pg_ok,
        postgres: if pg_ok { "up" } else { "down" },
        realms,
    };
    let code = if pg_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (code, Json(body))
}

async fn futures_join<F: std::future::Future<Output = RealmReady> + Send + 'static>(
    futs: impl Iterator<Item = F>,
) -> Vec<RealmReady> {
    let handles: Vec<_> = futs.map(tokio::spawn).collect();
    let mut out = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(r) = h.await {
            out.push(r);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, header};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn state_with_dead_backends() -> AppState {
        // Nothing listens on port 9; lazy pools fail fast on first use.
        let pg = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(500))
            .connect_lazy("postgres://x@127.0.0.1:9/x")
            .unwrap();
        let realm = midgard_core::RealmConfig {
            id: "hr".into(),
            name: "HR".into(),
            mode: None,
            packetver: None,
            db: serde_json::from_value(serde_json::json!({"url": "mysql://x@127.0.0.1:9/x"}))
                .unwrap(),
            password_scheme: Default::default(),
            delivery: Default::default(),
            gm_group_min: 10,
            online_hides_gm: true,
            data: None,
            status: None,
            timezone: None,
            enabled: true,
            signup_game_account: true,
            role_groups: Default::default(),
            groups: Vec::new(),
        };
        let realms = vec![RealmPools::connect_lazy(&realm).unwrap()];
        let key = midgard_core::secret::SecretKey::from_base64(
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        )
        .unwrap();
        let api =
            crate::api::ApiShared::new(Default::default(), key, crate::mail::Mailer::Log, &realms);
        AppState {
            pg,
            realms: Arc::new(realms),
            api: Arc::new(api),
        }
    }

    #[tokio::test]
    async fn handlers_finish_when_the_client_goes_away() {
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = done.clone();
        let app = Router::new()
            .route(
                "/slow",
                get(move || async move {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                }),
            )
            .layer(axum::middleware::from_fn(run_to_completion));
        let req = Request::get("/slow").body(Body::empty()).unwrap();
        // The client hangs up after 5 ms: hyper drops the response future.
        assert!(
            tokio::time::timeout(Duration::from_millis(5), app.oneshot(req))
                .await
                .is_err()
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn healthz_is_ok_without_backends() {
        let res = router(state_with_dead_backends())
            .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn readyz_reports_each_backend() {
        let res = router(state_with_dead_backends())
            .oneshot(Request::get("/readyz").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["postgres"], "down");
        assert_eq!(
            v["realms"][0],
            serde_json::json!({"id": "hr", "status": "down"})
        );
    }

    /// Needs `pnpm --dir frontend build` (CI builds the frontend first); skipped otherwise.
    #[tokio::test]
    async fn serves_the_embedded_frontend() {
        let app = router(state_with_dead_backends());
        let get = |path: &str, headers: &[(&str, &str)]| {
            let mut r = Request::get(path);
            for (k, v) in headers {
                r = r.header(*k, *v);
            }
            app.clone().oneshot(r.body(Body::empty()).unwrap())
        };
        let root = get("/", &[]).await.unwrap();
        if root.status() == StatusCode::SERVICE_UNAVAILABLE {
            eprintln!("frontend/dist missing: skipped");
            return;
        }
        assert_eq!(root.status(), StatusCode::OK);
        assert!(
            root.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        assert_eq!(root.headers()[header::CACHE_CONTROL], "no-cache");
        let csp = root.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp.contains("script-src 'self';"), "{csp}");
        let html = String::from_utf8(
            root.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();

        let deep = get("/me/accounts", &[("accept-encoding", "br")])
            .await
            .unwrap();
        assert_eq!(
            deep.status(),
            StatusCode::OK,
            "client-side routes get index.html"
        );
        // pages are built per request (head tags, theme version) and sent uncompressed; assets are pre-compressed
        assert!(deep.headers().get(header::CONTENT_ENCODING).is_none());
        let deep_etag = deep.headers()[header::ETAG].clone();
        let cached = get(
            "/me/accounts",
            &[("if-none-match", deep_etag.to_str().unwrap())],
        )
        .await
        .unwrap();
        assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);

        let asset = html
            .split('"')
            .find(|s| s.starts_with("/assets/") && s.ends_with(".js"))
            .expect("index.html links a script");
        let js = get(asset, &[("accept-encoding", "gzip, br;q=0")])
            .await
            .unwrap();
        assert_eq!(js.status(), StatusCode::OK);
        assert_eq!(
            js.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(js.headers()[header::CONTENT_ENCODING], "gzip");
        assert!(
            js.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .contains("javascript")
        );

        assert_eq!(
            get("/assets/nope.js", &[]).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        let font = get("/fonts/cinzel.woff2", &[]).await.unwrap();
        assert_eq!(font.status(), StatusCode::OK);
        assert_eq!(
            font.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
            "*",
            "the sandboxed launcher preview loads this font cross-origin"
        );
        assert_eq!(
            get("/robots.txt", &[]).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        let api = get("/api/v1/nope", &[]).await.unwrap();
        assert_eq!(
            api.status(),
            StatusCode::NOT_FOUND,
            "unknown API paths never get the page"
        );
        assert!(api.headers().contains_key(header::X_CONTENT_TYPE_OPTIONS));
    }
}
