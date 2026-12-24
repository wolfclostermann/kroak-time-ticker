use crate::catalog::CatalogStore;
use crate::config::Config;
use crate::contract;
use crate::ngrok_tunnel;
use crate::requests::{CancelError, NewRequest, RequestStore, SubmitError, MAX_COMMENT_LEN, MAX_FIELD_LEN};
use crate::state::{fetch_state, KaraokeState};
use anyhow::Result;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Json, Response},
    routing::{get, post},
    Router,
};
use serde::Deserialize;
use tower_http::compression::CompressionLayer;
use std::{
    net::SocketAddr,
    sync::{Arc, RwLock},
};
use tokio::sync::Notify;
use tokio::time::Duration;
use tower_http::cors::CorsLayer;

pub type SharedConfig = Arc<RwLock<Config>>;
type SharedState = Arc<RwLock<Option<KaraokeState>>>;

/// URLs resolved once at startup (local IP lookup), plus the ngrok tunnel's
/// state. Either
/// printed directly (headless) or handed to the TUI to show in its status
/// pane, since the TUI owns the terminal and raw `println!`/log output
/// would corrupt its display.
#[derive(Debug, Clone)]
pub struct StartupInfo {
    pub upstream_url: String,
    pub local_dashboard_url: String,
    pub local_scroll_url: String,
    pub local_api_url: String,
    pub lan_dashboard_url: String,
    pub lan_scroll_url: String,
    /// Live, unlike the rest: the tunnel reconnects by itself after a network
    /// drop, and its URL can change if it has to start a fresh session.
    pub ngrok: ngrok_tunnel::SharedNgrokState,
    /// `None` when `[requests]` is disabled; otherwise the address kroak-time
    /// should poll, or why the request contract couldn't be loaded.
    pub request_server: Option<std::result::Result<String, String>>,
}

const LIST_HTML:   &str = include_str!("static/list.html");
const SCROLL_HTML: &str = include_str!("static/scroll.html");

fn render_scroll_html(scroll_cfg: &crate::config::ScrollConfig, ticker_cfg: &crate::config::TickerConfig) -> String {
    SCROLL_HTML
        .replace("__SCROLL_CFG__", &serde_json::to_string(scroll_cfg).expect("ScrollConfig is always serializable"))
        .replace("__TICKER_CFG__", &serde_json::to_string(ticker_cfg).expect("TickerConfig is always serializable"))
}

fn render_list_html(cfg: &crate::config::TickerConfig, requests_cfg: &crate::config::RequestsConfig) -> String {
    // Only what the page needs from [requests] — not file paths.
    let requests_page_cfg = serde_json::json!({
        "enabled": requests_cfg.enabled,
        "comment_field": requests_cfg.comment_field,
    });
    LIST_HTML
        .replace(
            "__TICKER_CFG__",
            &serde_json::to_string(cfg).expect("TickerConfig is always serializable"),
        )
        .replace("__REQUESTS_CFG__", &requests_page_cfg.to_string())
}

/// Runs the HTTP server against a shared, live config: pages and the poll
/// loop re-read `cfg` on every request/tick, so edits made through the TUI
/// (which writes into the same `Arc<RwLock<Config>>`) take effect on the
/// next page load or poll without a restart. `server.*` and `[ngrok]` are
/// the exception — the listener and tunnel are only ever bound once, from
/// the config snapshot at startup.
pub async fn run(
    cfg: SharedConfig,
    shutdown: Arc<Notify>,
    startup_info_tx: Option<std::sync::mpsc::Sender<StartupInfo>>,
    request_store: RequestStore,
) -> Result<()> {
    let shared: SharedState = Arc::new(RwLock::new(None));
    let startup = cfg.read().unwrap().clone();

    // Background task: poll the upstream kroak-time API, re-reading the
    // upstream URL and interval from the shared config every cycle. Each
    // state also goes to the request store, so singers can follow their
    // requests into the rotation and onto the stage.
    // With `catalog_path` set to kroak-time-pro's catalogue URL, the same
    // loop also fetches the catalogue whenever its `catalog_serial` moves.
    let catalog = CatalogStore::new();
    let poll_shared = shared.clone();
    let poll_cfg = cfg.clone();
    let poll_store = request_store.clone();
    let poll_catalog = catalog.clone();

    tokio::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        loop {
            let (upstream_url, interval_ms, catalog_url) = {
                let cfg = poll_cfg.read().unwrap();
                let r = &cfg.requests;
                let catalog_url = (r.enabled && crate::catalog::is_url(&r.catalog_path)).then(|| r.catalog_path.clone());
                (cfg.ticker.upstream_url.clone(), cfg.ticker.poll_interval_ms, catalog_url)
            };
            match fetch_state(&upstream_url).await {
                Ok(state) => {
                    if let Some(url) = catalog_url {
                        poll_catalog.follow(&client, &url, state.catalog_serial).await;
                    }
                    poll_store.observe(state.clone());
                    *poll_shared.write().unwrap() = Some(state);
                }
                Err(e) => {
                    tracing::warn!("Upstream fetch error: {}", e);
                }
            }
            tokio::time::sleep(Duration::from_millis(interval_ms)).await;
        }
    });

    // Song requests: the catalog (loaded in the background so it's warm
    // before the first singer opens the form), and the contract-driven
    // server kroak-time polls. Like `server.*`, whether that server runs is
    // decided once at startup.
    let request_server = if startup.requests.enabled {
        let warm = catalog.clone();
        let catalog_path = startup.requests.catalog_path.clone();
        tokio::task::spawn_blocking(move || warm.refresh(&catalog_path));

        let contract_path = crate::paths::resolve(&startup.requests.contract_path);
        match contract::ensure_contract_file(&contract_path).and_then(|_| contract::load(&contract_path)) {
            Ok(c) => {
                let addr = c.listen;
                request_store.set_source(&c.source_id);
                let store = request_store.clone();
                tokio::spawn(async move {
                    if let Err(e) = contract::run_server(c, store).await {
                        tracing::error!("Request server stopped: {e:#}");
                    }
                });
                Some(Ok(format!("http://{addr}/  (contract: {})", contract_path.display())))
            }
            Err(e) => {
                tracing::error!("Request contract: {e:#}");
                Some(Err(format!("{e:#}")))
            }
        }
    } else {
        None
    };

    let list_cfg = cfg.clone();
    let scroll_cfg = cfg.clone();
    let catalog_cfg = cfg.clone();
    let submit_cfg = cfg.clone();
    let mine_cfg = cfg.clone();
    let mine_store = request_store.clone();
    let (cancel_cfg, cancel_store) = (cfg.clone(), request_store.clone());
    let (dismiss_cfg, dismiss_store) = (cfg.clone(), request_store.clone());

    let app = Router::new()
        .route(
            "/",
            get(move || {
                let cfg = list_cfg.clone();
                async move {
                    let cfg = cfg.read().unwrap();
                    Html(render_list_html(&cfg.ticker, &cfg.requests))
                }
            }),
        )
        .route(
            "/api/catalog",
            get(move |headers: HeaderMap| {
                let cfg = catalog_cfg.clone();
                let catalog = catalog.clone();
                async move { catalog_handler(cfg, catalog, headers).await }
            })
            .layer(CompressionLayer::new()),
        )
        .route(
            "/api/request",
            post(move |Json(body): Json<RequestBody>| {
                let cfg = submit_cfg.clone();
                let store = request_store.clone();
                async move { submit_handler(cfg, store, body) }
            }),
        )
        .route(
            "/api/my-requests",
            get(move |Query(q): Query<MyRequestsQuery>| {
                let enabled = mine_cfg.read().unwrap().requests.enabled;
                let store = mine_store.clone();
                async move { my_requests_handler(enabled, store, q) }
            }),
        )
        .route(
            "/api/my-requests/cancel",
            post(move |Json(body): Json<MyRequestAction>| {
                let enabled = cancel_cfg.read().unwrap().requests.enabled;
                let store = cancel_store.clone();
                async move { cancel_handler(enabled, store, body) }
            }),
        )
        .route(
            "/api/my-requests/dismiss",
            post(move |Json(body): Json<MyRequestAction>| {
                let enabled = dismiss_cfg.read().unwrap().requests.enabled;
                let store = dismiss_store.clone();
                async move { dismiss_handler(enabled, store, body) }
            }),
        )
        .route(
            "/scroll",
            get(move || {
                let cfg = scroll_cfg.clone();
                async move {
                    let cfg = cfg.read().unwrap();
                    Html(render_scroll_html(&cfg.scroll, &cfg.ticker))
                }
            }),
        )
        .route("/api/state", get(api_state_handler))
        .layer(CorsLayer::permissive())
        .with_state(shared);

    let addr: SocketAddr = format!("{}:{}", startup.server.bind_address, startup.server.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;

    let forward_host = if startup.server.bind_address == "0.0.0.0" {
        "127.0.0.1"
    } else {
        &startup.server.bind_address
    };
    let ngrok = ngrok_tunnel::spawn(&startup.ngrok, forward_host, startup.server.port);

    let local_ip = get_local_ip().unwrap_or_else(|| "<your-machine-ip>".to_string());
    let port = startup.server.port;
    let info = StartupInfo {
        upstream_url: startup.ticker.upstream_url.clone(),
        local_dashboard_url: format!("http://localhost:{port}/"),
        local_scroll_url: format!("http://localhost:{port}/scroll"),
        local_api_url: format!("http://localhost:{port}/api/state"),
        lan_dashboard_url: format!("http://{local_ip}:{port}/"),
        lan_scroll_url: format!("http://{local_ip}:{port}/scroll"),
        ngrok,
        request_server,
    };

    match startup_info_tx {
        Some(tx) => {
            let _ = tx.send(info);
        }
        None => {
            // Headless prints once, so give the tunnel a moment to come up
            // first; later changes are logged.
            for _ in 0..100 {
                if !matches!(*info.ngrok.read().unwrap(), ngrok_tunnel::NgrokState::Connecting { error: None }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            print_startup_info(&info)
        }
    }

    axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown.notified().await })
        .await?;

    Ok(())
}

fn print_startup_info(info: &StartupInfo) {
    println!();
    println!("kroak-time-ticker is running");
    println!("────────────────────────────────────────────────");
    println!("  Upstream  :  {}", info.upstream_url);
    println!("  Dashboard :  {}", info.local_dashboard_url);
    println!("  OBS Scroll:  {}  (1920×1080)", info.local_scroll_url);
    println!("  JSON API  :  {}", info.local_api_url);
    println!();
    println!("  From other machines on your network:");
    println!("  Dashboard :  {}", info.lan_dashboard_url);
    println!("  OBS Scroll:  {}", info.lan_scroll_url);
    match &*info.ngrok.read().unwrap() {
        ngrok_tunnel::NgrokState::Disabled => {}
        ngrok_tunnel::NgrokState::Online { url } => {
            println!();
            println!("  From anywhere via ngrok:");
            println!("  Dashboard :  {url}/");
            println!("  OBS Scroll:  {url}/scroll");
        }
        ngrok_tunnel::NgrokState::Connecting { error: Some(err) }
        | ngrok_tunnel::NgrokState::Reconnecting { error: err, .. } => {
            println!();
            println!("  ⚠ ngrok could not connect ({err}) — retrying; the log will say when it's up.");
        }
        ngrok_tunnel::NgrokState::Connecting { error: None } => {
            println!();
            println!("  ngrok is still connecting — the log will say when it's up.");
        }
    }
    match &info.request_server {
        Some(Ok(addr)) => {
            println!();
            println!("  Song requests for kroak-time:  {addr}");
        }
        Some(Err(err)) => {
            println!();
            println!("  ⚠ Song requests are enabled but the request contract failed: {err}");
        }
        None => {}
    }
    println!("────────────────────────────────────────────────");
    println!("Press Ctrl+C to stop.");
    println!();
}

fn get_local_ip() -> Option<String> {
    use std::net::UdpSocket;
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    sock.local_addr().ok().map(|a| a.ip().to_string())
}

/// `GET /api/catalog`: the whole catalog as one compact JSON blob (see
/// catalog.rs), fetched by the singer page only after it has loaded. ETag +
/// `no-cache` means repeat visits revalidate with a cheap 304.
async fn catalog_handler(cfg: SharedConfig, catalog: CatalogStore, headers: HeaderMap) -> Response {
    let (enabled, path) = {
        let cfg = cfg.read().unwrap();
        (cfg.requests.enabled, cfg.requests.catalog_path.clone())
    };
    if !enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    // Cheap when nothing changed (one stat); reloads if the file did.
    let refresher = catalog.clone();
    let _ = tokio::task::spawn_blocking(move || refresher.refresh(&path)).await;

    let Some(served) = catalog.current() else {
        let msg = catalog.last_error().unwrap_or_else(|| "catalog not loaded".into());
        tracing::warn!("Catalog requested but unavailable: {msg}");
        // An empty catalog still lets singers type requests freehand.
        return Json(serde_json::json!({ "artists": [], "songs": [] })).into_response();
    };
    let not_modified = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == served.etag));
    let common = [(header::ETAG, served.etag.clone()), (header::CACHE_CONTROL, "no-cache".to_string())];
    if not_modified {
        return (StatusCode::NOT_MODIFIED, common).into_response();
    }
    (
        common,
        [(header::CONTENT_TYPE, "application/json")],
        served.json.clone(),
    )
        .into_response()
}

#[derive(Deserialize)]
struct RequestBody {
    #[serde(default)]
    singer: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    key_change: i32,
    #[serde(default)]
    device_id: String,
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    in_catalog: bool,
    #[serde(default)]
    comment: String,
}

fn clean(s: &str) -> String {
    clean_to(s, MAX_FIELD_LEN)
}

fn clean_to(s: &str, max_len: usize) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max_len).collect()
}

/// Shown when a singer name has no letter or digit besides emoticons ("<3", ":D", "<>"):
/// kroak-time-pro would find no singer in it (`singer_name`).
const NO_NAME_ERROR: &str = "Please put your name in, with at least one letter or number, so the host knows who to call up.";

fn clean_device_id(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect()
}

#[derive(Deserialize)]
struct MyRequestsQuery {
    #[serde(default)]
    device: String,
}

/// `GET /api/my-requests?device=…`: tonight's requests from one phone, with
/// where each has got to and any message from the host. The device id is a
/// random secret kept on that phone, so it's what scopes the answer.
fn my_requests_handler(enabled: bool, store: RequestStore, q: MyRequestsQuery) -> Response {
    let device = clean_device_id(&q.device);
    if !enabled || device.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "requests": store.for_device(&device) })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct MyRequestAction {
    #[serde(default)]
    device: String,
    #[serde(default)]
    request_id: i64,
}

/// `POST /api/my-requests/cancel` `{device, request_id}`: the singer
/// removing one of their own requests (the × on "Your requests").
fn cancel_handler(enabled: bool, store: RequestStore, body: MyRequestAction) -> Response {
    let device = clean_device_id(&body.device);
    if !enabled || device.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let reply = |status: StatusCode, v: serde_json::Value| (status, Json(v)).into_response();
    match store.cancel(&device, body.request_id) {
        Ok(c) => {
            if c.was_taken {
                tracing::warn!(
                    "{} cancelled request #{} “{}” after kroak-time took it — remove it there by hand",
                    c.singer, body.request_id, c.title
                );
            } else {
                tracing::info!("{} cancelled request #{} “{}” before kroak-time took it", c.singer, body.request_id, c.title);
            }
            reply(StatusCode::OK, serde_json::json!({ "ok": true }))
        }
        Err(CancelError::NotFound) => reply(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "ok": false, "error": "That request isn't there any more." }),
        ),
        Err(CancelError::AlreadySung) => reply(
            StatusCode::CONFLICT,
            serde_json::json!({ "ok": false, "error": "That one's already been on stage." }),
        ),
    }
}

/// `POST /api/my-requests/dismiss` `{device, request_id}`: the singer closing
/// a message from the host.
fn dismiss_handler(enabled: bool, store: RequestStore, body: MyRequestAction) -> Response {
    let device = clean_device_id(&body.device);
    if !enabled || device.is_empty() || !store.dismiss_message(&device, body.request_id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(serde_json::json!({ "ok": true })).into_response()
}

/// `POST /api/request` from the singer page's request form.
fn submit_handler(cfg: SharedConfig, store: RequestStore, body: RequestBody) -> Response {
    let (enabled, max_pending, comment_field, dup_window_secs) = {
        let cfg = cfg.read().unwrap();
        let r = &cfg.requests;
        let dup_window_secs = i64::try_from(r.duplicate_window_minutes.saturating_mul(60)).unwrap_or(i64::MAX);
        (r.enabled, r.max_pending_per_device, r.comment_field, dup_window_secs)
    };
    let reply = |status: StatusCode, v: serde_json::Value| (status, Json(v)).into_response();
    if !enabled {
        return reply(StatusCode::NOT_FOUND, serde_json::json!({ "ok": false, "error": "Song requests are switched off." }));
    }

    let singer = clean(&body.singer);
    let artist = clean(&body.artist);
    let title = clean(&body.title);
    if singer.is_empty() || title.is_empty() {
        return reply(StatusCode::BAD_REQUEST, serde_json::json!({ "ok": false, "error": "Please fill in your name and a song title." }));
    }
    if !crate::singer_name::is_name(&singer) {
        return reply(StatusCode::BAD_REQUEST, serde_json::json!({ "ok": false, "error": NO_NAME_ERROR }));
    }
    let fingerprint: String = body.fingerprint.chars().filter(|c| c.is_ascii_alphanumeric()).take(64).collect();
    let mut device_id = clean_device_id(&body.device_id);
    if device_id.is_empty() {
        // No usable localStorage id (old browser / JS error) — fall back to
        // the fingerprint so the host still sees something stable.
        device_id = format!("fp-{fingerprint}");
    }

    let new = NewRequest {
        singer,
        artist,
        title,
        key_change: body.key_change.clamp(-6, 6),
        device_id,
        fingerprint,
        in_catalog: body.in_catalog,
        // Ignored while the form hides the box, so a stale page can't sneak one in.
        comment: if comment_field { clean_to(&body.comment, MAX_COMMENT_LEN) } else { String::new() },
    };
    match store.submit(new, max_pending, dup_window_secs) {
        Ok(r) => {
            tracing::info!(
                "Song request #{} from {} ({}): {} — {} (key {:+})",
                r.request_id, r.singer, r.device_code(), r.artist, r.title, r.key_change
            );
            reply(StatusCode::OK, serde_json::json!({ "ok": true, "request_id": r.request_id }))
        }
        Err(SubmitError::NotAccepting) => reply(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({ "ok": false, "error": "Requests are closed right now — please ask the host." }),
        ),
        Err(SubmitError::TooManyPending(n)) => reply(
            StatusCode::TOO_MANY_REQUESTS,
            serde_json::json!({ "ok": false, "error": format!("You already have {n} requests waiting — give the host a chance to add them first.") }),
        ),
        Err(SubmitError::Duplicate { singer, title, secs_ago }) => {
            tracing::info!("Refused repeat of “{title}” for {singer} (first sent {secs_ago}s ago)");
            reply(
                StatusCode::CONFLICT,
                serde_json::json!({
                    "ok": false,
                    "duplicate": true,
                    "error": format!("“{title}” for {singer} already reached the host {} — no need to send it again.", ago(secs_ago)),
                }),
            )
        }
    }
}

fn ago(secs: i64) -> String {
    match secs {
        ..=59 => "a moment ago".to_string(),
        60..=119 => "a minute ago".to_string(),
        120..=3599 => format!("{} minutes ago", secs / 60),
        3600..=7199 => "an hour ago".to_string(),
        _ => format!("{} hours ago", secs / 3600),
    }
}

async fn api_state_handler(State(state): State<SharedState>) -> impl IntoResponse {
    match state.read().unwrap().clone() {
        Some(s) => Json(s).into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "status": "not_ready",
                "message": "Upstream not yet reachable"
            })),
        )
            .into_response(),
    }
}
