//! 송내중앙중학교 기상관측소 서버.
//!
//! - `GET /`               : 기상 대시보드 (static/index.html)
//! - `GET /test.html`      : ZENTRA API 테스트 페이지
//! - `GET /api/dashboard`  : 대시보드 데이터 (`?range=24h|7d`), 수집기가 모은 메모리 데이터에서 계산
//! - `GET /api/status`     : 토큰·기기·수집기 상태
//! - `GET /api/devices`, `GET /api/data` : ZENTRA v5 프록시 (테스트 페이지용, 응답 그대로 전달)
//!
//! 토큰은 `ZENTRA_API_TOKEN` 환경변수(Railway) 또는 로컬의 `API_key_Zentracloud.txt`에서 읽고,
//! 서버 밖으로 내보내지 않는다.

mod collector;
mod store;
mod weather;
mod zentra;

use std::sync::Arc;

use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::RwLock;
use tower_http::services::ServeDir;

use store::{Range, Store};

const KEY_FILE: &str = "API_key_Zentracloud.txt";

struct AppState {
    zentra: Option<zentra::Client>,
    default_device_id: Option<String>,
    store: Arc<RwLock<Store>>,
}

#[derive(Deserialize)]
struct DataQuery {
    device_id: Option<String>,
    /// `<n><m|h|d|w>`, 예: `24h`. start/end와 함께 쓰지 않는다.
    window: Option<String>,
    /// ISO-8601, 예: `2026-12-08T06:00:00Z`
    start: Option<String>,
    end: Option<String>,
    /// 이전 응답 `pagination.next_token`
    next_token: Option<String>,
}

#[derive(Deserialize)]
struct DashboardQuery {
    range: Option<String>,
}

#[tokio::main]
async fn main() {
    let state = Arc::new(AppState {
        zentra: load_token().map(zentra::Client::new),
        default_device_id: load_default_device_id(),
        store: Arc::new(RwLock::new(Store::default())),
    });
    match &state.zentra {
        Some(client) => {
            tokio::spawn(collector::run(client.clone(), state.default_device_id.clone(), state.store.clone()));
        }
        None => eprintln!("경고: ZENTRA_API_TOKEN 또는 {KEY_FILE}이 비어 있어 데이터를 수집하지 않습니다."),
    }

    let static_dir = std::env::var("STATIC_DIR").unwrap_or_else(|_| "static".into());
    let app = Router::new()
        .route("/api/status", get(status))
        .route("/api/dashboard", get(dashboard))
        .route("/api/devices", get(devices))
        .route("/api/data", get(data))
        .fallback_service(ServeDir::new(static_dir))
        .with_state(state);

    let port = std::env::var("PORT").unwrap_or_else(|_| "8080".into());
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}"))
        .await
        .expect("포트 바인딩 실패");
    println!("listening on :{port}");
    axum::serve(listener, app).await.expect("서버 오류");
}

fn load_token() -> Option<String> {
    non_empty(std::env::var("ZENTRA_API_TOKEN").ok())
        .or_else(|| non_empty(std::fs::read_to_string(KEY_FILE).ok()))
}

/// 형식이 맞지 않는 값(예: 실수로 넣은 API 키)은 `/api/status`로 새지 않도록 버린다.
fn load_default_device_id() -> Option<String> {
    let id = non_empty(std::env::var("ZENTRA_DEVICE_ID").ok())?;
    if is_valid_device_id(&id) {
        Some(id)
    } else {
        eprintln!("경고: ZENTRA_DEVICE_ID 형식이 올바르지 않아 무시합니다(영문·숫자·'-', 32자 이하).");
        None
    }
}

/// device_id는 ZENTRA URL 경로에 들어가므로 영숫자와 '-'만 허용한다.
fn is_valid_device_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

async fn status(State(state): State<Arc<AppState>>) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "token_configured": state.zentra.is_some(),
            "default_device_id": state.default_device_id,
            "collector": state.store.read().await.summary(),
        }),
    )
}

async fn dashboard(State(state): State<Arc<AppState>>, Query(q): Query<DashboardQuery>) -> Response {
    let range = match q.range.as_deref() {
        None | Some("24h") => Range::Day,
        Some("7d") => Range::Week,
        Some(_) => return error(StatusCode::BAD_REQUEST, "range는 24h 또는 7d만 쓸 수 있습니다."),
    };
    let body = state.store.read().await.dashboard(range);
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

async fn devices(State(state): State<Arc<AppState>>) -> Response {
    proxy(&state, "/devices", &[("expand", "max_min_timestamp".into())]).await
}

async fn data(State(state): State<Arc<AppState>>, Query(q): Query<DataQuery>) -> Response {
    let Some(device_id) = non_empty(q.device_id).or_else(|| state.default_device_id.clone()) else {
        return error(StatusCode::BAD_REQUEST, "device_id(기기 ID)가 필요합니다.");
    };
    if !is_valid_device_id(&device_id) {
        return error(StatusCode::BAD_REQUEST, "device_id 형식이 올바르지 않습니다.");
    }

    let params: Vec<(&str, String)> = [
        ("window", q.window),
        ("start", q.start),
        ("end", q.end),
        ("next_token", q.next_token),
    ]
    .into_iter()
    .filter_map(|(k, v)| non_empty(v).map(|v| (k, v)))
    .collect();

    proxy(&state, &format!("/devices/{device_id}/data"), &params).await
}

async fn proxy(state: &AppState, path: &str, params: &[(&str, String)]) -> Response {
    let Some(client) = &state.zentra else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "서버에 ZENTRA API 토큰이 설정되지 않았습니다.");
    };

    match client.get(path, params).await {
        Ok(resp) => {
            let code = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let content_type = resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("text/plain; charset=utf-8")
                .to_string();
            match resp.text().await {
                Ok(body) => (code, [(header::CONTENT_TYPE, content_type)], body).into_response(),
                Err(e) => error(StatusCode::BAD_GATEWAY, &format!("ZENTRA 응답 읽기 실패: {e}")),
            }
        }
        Err(e) => error(StatusCode::BAD_GATEWAY, &format!("ZENTRA 요청 실패: {e}")),
    }
}

fn error(code: StatusCode, msg: &str) -> Response {
    json_response(code, json!({ "error": msg }))
}

fn json_response(code: StatusCode, body: serde_json::Value) -> Response {
    (code, Json(body)).into_response()
}
