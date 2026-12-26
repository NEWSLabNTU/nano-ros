//! The page, its state and its routes.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Path as UrlPath, Request, State as AxState},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_stream::{StreamExt as _, wrappers::BroadcastStream};

mod assets {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

/// Where the last refresh stands.
#[derive(Clone, Debug, Serialize)]
pub struct Status {
    /// `starting`, `refreshing`, `ok` or `error`.
    pub state: &'static str,
    /// What the last refresh said (its error output when it failed).
    pub message: String,
    /// The views on the page predate the sources: the last refresh failed.
    pub stale: bool,
    /// When this status was set, in ms since the Unix epoch.
    pub at_ms: u128,
}

impl Status {
    pub fn new(state: &'static str, message: impl Into<String>, stale: bool) -> Self {
        Status {
            state,
            message: message.into(),
            stale,
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis()),
        }
    }
}

pub struct State {
    pub ws: PathBuf,
    pub port: u16,
    pub editor: Option<String>,
    views: RwLock<BTreeMap<String, Value>>,
    status: RwLock<Status>,
    tx: broadcast::Sender<&'static str>,
    refresh: RwLock<Option<crate::refresh::Handle>>,
}

impl State {
    pub fn new(ws: PathBuf, port: u16, editor: Option<String>) -> Self {
        let (tx, _) = broadcast::channel(16);
        State {
            ws,
            port,
            editor,
            views: RwLock::new(BTreeMap::new()),
            status: RwLock::new(Status::new("starting", "", false)),
            tx,
            refresh: RwLock::new(None),
        }
    }

    pub fn set_refresh(&self, h: crate::refresh::Handle) {
        *self.refresh.write().unwrap() = Some(h);
    }

    pub fn set_status(&self, s: Status) {
        *self.status.write().unwrap() = s;
        let _ = self.tx.send("status");
    }

    pub fn status(&self) -> Status {
        self.status.read().unwrap().clone()
    }

    /// Read every `build/nros/view/*.json`; push to the page when any
    /// changed. Returns how many views there are.
    pub fn load_views(&self) -> usize {
        let views = read_views(&self.ws);
        let n = views.len();
        let mut cur = self.views.write().unwrap();
        if *cur != views {
            *cur = views;
            drop(cur);
            let _ = self.tx.send("views");
        }
        n
    }
}

/// Every view file under `<ws>/build/nros/view/`, by bringup. A file that
/// is not valid JSON is skipped: `nros dev view-data` writes atomically, so
/// that is never a half-written one.
pub fn read_views(ws: &Path) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(ws.join("build/nros/view")) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "json")
            && let (Some(stem), Ok(text)) = (
                p.file_stem().and_then(|s| s.to_str()),
                std::fs::read_to_string(&p),
            )
            && let Ok(v) = serde_json::from_str::<Value>(&text)
        {
            out.insert(stem.to_string(), v);
        }
    }
    out
}

pub fn router(state: Arc<State>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/assets/*path", get(asset))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/state", get(api_state))
        .route("/api/events", get(events))
        .route("/api/open", post(open))
        .route("/api/refresh", post(refresh))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

/// The names this server answers to: a page another site loads cannot reach
/// it through a rebound DNS name, and a POST must come from its own page.
fn allowed(port: u16) -> [String; 2] {
    [format!("127.0.0.1:{port}"), format!("localhost:{port}")]
}

/// Refuse a request whose `Host` is not this server, and a state-changing
/// one whose `Origin` is not this page.
pub fn admits(headers: &HeaderMap, port: u16, mutating: bool) -> bool {
    let ok = allowed(port);
    let host_ok = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|h| ok.iter().any(|a| a == h));
    if !host_ok {
        return false;
    }
    if !mutating {
        return true;
    }
    headers
        .get(header::ORIGIN)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|o| ok.iter().any(|a| o == format!("http://{a}")))
}

async fn guard(AxState(state): AxState<Arc<State>>, req: Request, next: Next) -> Response {
    let mutating = req.method() != axum::http::Method::GET;
    if !admits(req.headers(), state.port, mutating) {
        return (
            StatusCode::FORBIDDEN,
            "nros view: request refused (host or origin)",
        )
            .into_response();
    }
    next.run(req).await
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html") => "text/html; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        _ => "text/plain; charset=utf-8",
    }
}

fn serve(path: &str) -> Response {
    match assets::ASSETS.iter().find(|(p, _)| *p == path) {
        Some((p, bytes)) => ([(header::CONTENT_TYPE, content_type(p))], *bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn index() -> Response {
    serve("index.html")
}

async fn asset(UrlPath(path): UrlPath<String>) -> Response {
    serve(&path)
}

async fn api_state(AxState(state): AxState<Arc<State>>) -> Json<Value> {
    let views = state.views.read().unwrap().clone();
    Json(json!({
        "workspace": state.ws.display().to_string(),
        "editor": state.editor.is_some(),
        "status": state.status(),
        "views": views,
    }))
}

async fn events(
    AxState(state): AxState<Arc<State>>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, std::convert::Infallible>>> {
    let stream = BroadcastStream::new(state.tx.subscribe())
        .filter_map(|m| m.ok())
        .map(|kind| Ok(Event::default().event("update").data(kind)));
    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Debug, Deserialize)]
pub struct OpenRequest {
    /// Workspace-relative, as the view file states origins.
    pub file: String,
    pub line: Option<u32>,
}

/// `file` inside the workspace, resolved; `None` when it is outside it or
/// does not exist.
pub fn inside(ws: &Path, file: &str) -> Option<PathBuf> {
    let p = ws.join(file).canonicalize().ok()?;
    (p.starts_with(ws) && p.is_file()).then_some(p)
}

async fn open(AxState(state): AxState<Arc<State>>, Json(req): Json<OpenRequest>) -> Response {
    let Some(path) = inside(&state.ws, &req.file) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("{} is not a file in the workspace", req.file) })),
        )
            .into_response();
    };
    let Some(template) = &state.editor else {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "no editor: start `nros view --editor 'code -g {file}:{line}'`, or set NROS_VIEW_EDITOR, VISUAL or EDITOR" })),
        )
            .into_response();
    };
    let argv = crate::editor::command(template, &path, req.line.unwrap_or(1));
    match crate::editor::spawn(&argv) {
        Ok(()) => Json(json!({ "command": argv })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("starting {}: {e}", argv[0]) })),
        )
            .into_response(),
    }
}

async fn refresh(AxState(state): AxState<Arc<State>>) -> Response {
    match state.refresh.read().unwrap().as_ref() {
        Some(h) => {
            h.request();
            StatusCode::ACCEPTED.into_response()
        }
        None => (StatusCode::CONFLICT, "nros view: started with --no-refresh").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use tower::ServiceExt as _;

    fn ws() -> tempfile::TempDir {
        let ws = tempfile::tempdir().unwrap();
        let v = ws.path().join("build/nros/view");
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(
            v.join("demo.json"),
            r#"{"schema":"nros-design-view","version":1}"#,
        )
        .unwrap();
        std::fs::write(v.join("broken.json"), "{").unwrap();
        std::fs::create_dir_all(ws.path().join("src/pkg")).unwrap();
        std::fs::write(ws.path().join("src/pkg/a.cpp"), "int x;").unwrap();
        ws
    }

    fn get(uri: &str, host: &str) -> Request {
        Request::builder()
            .uri(uri)
            .header("host", host)
            .body(Body::empty())
            .unwrap()
    }

    #[test]
    fn host_and_origin_are_checked() {
        let mut h = HeaderMap::new();
        assert!(!admits(&h, 8000, false), "no host");
        h.insert(header::HOST, "evil.example:8000".parse().unwrap());
        assert!(!admits(&h, 8000, false), "a rebound name");
        h.insert(header::HOST, "127.0.0.1:8000".parse().unwrap());
        assert!(admits(&h, 8000, false));
        assert!(!admits(&h, 8000, true), "a POST with no origin");
        h.insert(header::ORIGIN, "http://evil.example".parse().unwrap());
        assert!(!admits(&h, 8000, true));
        h.insert(header::ORIGIN, "http://localhost:8000".parse().unwrap());
        assert!(admits(&h, 8000, true));
    }

    #[test]
    fn only_files_inside_the_workspace_open() {
        let w = ws();
        let root = w.path().canonicalize().unwrap();
        assert!(inside(&root, "src/pkg/a.cpp").is_some());
        assert!(inside(&root, "../../etc/passwd").is_none());
        assert!(inside(&root, "src/pkg").is_none(), "a directory");
        assert!(inside(&root, "src/pkg/missing.cpp").is_none());
    }

    #[test]
    fn views_are_read_by_bringup_skipping_invalid_json() {
        let w = ws();
        let v = read_views(w.path());
        assert_eq!(v.keys().collect::<Vec<_>>(), ["demo"]);
    }

    #[tokio::test]
    async fn the_page_its_stack_and_the_state_are_served() {
        let w = ws();
        let s = Arc::new(State::new(w.path().canonicalize().unwrap(), 9, None));
        s.load_views();
        let app = router(s);
        let r = app.clone().oneshot(get("/", "127.0.0.1:9")).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        for p in [
            "/assets/js/app.js",
            "/assets/js/vendor/preact.module.js",
            "/assets/js/vendor/cytoscape.esm.min.js",
        ] {
            let r = app.clone().oneshot(get(p, "127.0.0.1:9")).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK, "{p}");
        }
        let r = app
            .clone()
            .oneshot(get("/api/state", "127.0.0.1:9"))
            .await
            .unwrap();
        let body: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap();
        assert_eq!(body["views"]["demo"]["schema"], "nros-design-view");
        let r = app.oneshot(get("/api/state", "attacker:9")).await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
    }

    /// GitHub #7850 -- of the vendored directory the page serves exactly what
    /// its licence notice names, and the notice: a file play_launch vendors
    /// but the notice does not cover (`cytoscape-expand-collapse.js` at the
    /// current pin) is not in the binary.
    #[tokio::test]
    async fn the_vendored_files_served_are_the_ones_the_notice_names() {
        let notice = assets::ASSETS
            .iter()
            .find(|(p, _)| *p == "js/vendor/THIRD_PARTY_LICENSES")
            .map(|(_, b)| std::str::from_utf8(b).unwrap())
            .expect("the notice is served");
        let mut named: Vec<String> = notice
            .lines()
            .filter_map(|l| l.trim().strip_prefix("Files:"))
            .flat_map(|rest| rest.split(','))
            .map(|f| format!("js/vendor/{}", f.trim()))
            .collect();
        named.push("js/vendor/THIRD_PARTY_LICENSES".into());
        named.sort();
        let mut served: Vec<String> = assets::ASSETS
            .iter()
            .map(|(p, _)| p.to_string())
            .filter(|p| p.starts_with("js/vendor/"))
            .collect();
        served.sort();
        assert_eq!(served, named);

        let w = ws();
        let app = router(Arc::new(State::new(
            w.path().canonicalize().unwrap(),
            9,
            None,
        )));
        let r = app
            .clone()
            .oneshot(get("/assets/js/vendor/THIRD_PARTY_LICENSES", "127.0.0.1:9"))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let r = app
            .oneshot(get(
                "/assets/js/vendor/cytoscape-expand-collapse.js",
                "127.0.0.1:9",
            ))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn open_refuses_a_path_outside_the_workspace_and_a_missing_editor() {
        let w = ws();
        let s = Arc::new(State::new(w.path().canonicalize().unwrap(), 9, None));
        let app = router(s);
        let post = |body: &str| {
            Request::builder()
                .method("POST")
                .uri("/api/open")
                .header("host", "127.0.0.1:9")
                .header("origin", "http://127.0.0.1:9")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let r = app
            .clone()
            .oneshot(post(r#"{"file":"../x","line":1}"#))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let r = app
            .oneshot(post(r#"{"file":"src/pkg/a.cpp","line":3}"#))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT, "no editor configured");
    }
}
