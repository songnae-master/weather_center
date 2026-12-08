//! ZENTRA Cloud 2.0 (v5) API 테스트 서버.
//!
//! - `GET /`             : 테스트 페이지
//! - `GET /api/status`   : 토큰 설정 여부, 기본 기기 ID
//! - `GET /api/devices`  : ZENTRA `GET /v5/devices` 프록시
//! - `GET /api/data`     : ZENTRA `GET /v5/devices/{device_id}/data` 프록시
//!
//! 프록시는 ZENTRA 응답(상태 코드와 본문)을 그대로 넘긴다.
//! 토큰은 `ZENTRA_API_TOKEN` 환경변수(Railway) 또는 로컬의 `API_key_Zentracloud.txt`에서 읽고,
//! 서버 밖으로 내보내지 않는다.

use std::{sync::Arc, time::Duration};

use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;

const ZENTRA_BASE: &str = "https://api.zentracloud.io/v5";
const KEY_FILE: &str = "API_key_Zentracloud.txt";

struct AppState {
    token: Option<String>,
    default_device_id: Option<String>,
    http: reqwest::Client,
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

#[tokio::main]
async fn main() {
    let state = Arc::new(AppState {
        token: load_token(),
        default_device_id: load_default_device_id(),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("HTTP 클라이언트 생성 실패"),
    });
    if state.token.is_none() {
        eprintln!("경고: ZENTRA_API_TOKEN 또는 {KEY_FILE}이 비어 있어 API 호출이 실패합니다.");
    }

    let app = Router::new()
        .route("/", get(|| async { Html(include_str!("../static/index.html")) }))
        .route("/api/status", get(status))
        .route("/api/devices", get(devices))
        .route("/api/data", get(data))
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
            "token_configured": state.token.is_some(),
            "default_device_id": state.default_device_id,
        }),
    )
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
    let Some(token) = state.token.as_deref() else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "서버에 ZENTRA API 토큰이 설정되지 않았습니다.");
    };

    let result = state
        .http
        .get(format!("{ZENTRA_BASE}{path}"))
        .bearer_auth(token)
        .query(params)
        .send()
        .await;

    match result {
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
