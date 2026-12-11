//! 송내중앙중학교 기상관측소 서버.
//!
//! - `GET /`               : 기상 대시보드 (static/index.html)
//! - `GET /api/dashboard`  : 대시보드 데이터 (`?range=24h|7d`), 수집기가 모은 메모리 데이터에서 계산
//! - `GET /api/status`     : 토큰·기기·수집기 상태
//! - `/api/reports*`        : 게시된 월간 리포트(공개)
//! - `/api/auth/*`, `/api/teacher/*`, `/api/admin/*` : 교사 로그인·수업·리포트 편집·장비 점검·계정 관리
//! - `/api/learn/*`         : 학생(수업코드) 관측 일지·하늘 사진
//!
//! `DATABASE_URL`이 있으면 수집한 원자료를 PostgreSQL에 쌓는다(`db.rs`). 없으면 메모리에만 두고
//! 로그인이 필요한 기능은 쓸 수 없다. 보안 설계는 docs/threat-model.md.
//!
//! 토큰은 `ZENTRA_API_TOKEN` 환경변수(Railway) 또는 로컬의 `API_key_Zentracloud.txt`에서 읽고,
//! 서버 밖으로 내보내지 않는다.

mod account;
mod api;
mod auth;
mod classes;
mod collector;
mod db;
mod equipment;
mod photos;
mod report;
mod store;
mod weather;
mod zentra;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::{
    extract::{DefaultBodyLimit, Query, State},
    http::{header, HeaderValue, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::RwLock;
use tower_http::{services::ServeDir, set_header::SetResponseHeaderLayer};

use store::{Range, Store};

const KEY_FILE: &str = "API_key_Zentracloud.txt";

pub struct AppState {
    zentra: Option<zentra::Client>,
    default_device_id: Option<String>,
    db: Option<PgPool>,
    store: Arc<RwLock<Store>>,
    limiter: auth::Limiter,
    /// 상태를 바꾸는 요청을 받을 출처(`PUBLIC_ORIGIN`, 쉼표로 여러 개). 비면 요청의 Host와 비교한다.
    origins: Vec<String>,
    reports: report::Cache,
}

impl AppState {
    fn new(zentra: Option<zentra::Client>, default_device_id: Option<String>, db: Option<PgPool>, origins: Vec<String>) -> Self {
        Self {
            zentra,
            default_device_id,
            db,
            store: Arc::new(RwLock::new(Store::default())),
            limiter: auth::Limiter::default(),
            origins,
            reports: report::Cache::default(),
        }
    }
}

#[derive(Deserialize)]
struct DashboardQuery {
    range: Option<String>,
}

#[tokio::main]
async fn main() {
    let db = non_empty(std::env::var("DATABASE_URL").ok()).map(|url| {
        // 오류 메시지에 접속 정보(비밀번호)가 섞이지 않도록 내용은 출력하지 않는다.
        db::connect_lazy(&url).unwrap_or_else(|_| panic!("DATABASE_URL 형식이 올바르지 않습니다."))
    });
    if db.is_none() {
        eprintln!("안내: DATABASE_URL이 없어 수집한 데이터를 메모리에만 보관합니다.");
    }
    // Railway가 붙여 준 서비스 자체 도메인(`RAILWAY_PUBLIC_DOMAIN`)도 같은 사이트이므로 함께 허용한다.
    let railway_origin = non_empty(std::env::var("RAILWAY_PUBLIC_DOMAIN").ok()).map(|d| format!("https://{d}"));
    let origins: Vec<String> = std::env::var("PUBLIC_ORIGIN")
        .unwrap_or_default()
        .split(',')
        .map(|o| o.trim().trim_end_matches('/').to_string())
        .filter(|o| !o.is_empty())
        .chain(railway_origin)
        .collect();
    if origins.is_empty() {
        eprintln!("안내: PUBLIC_ORIGIN이 없어 요청의 Host로 출처를 확인합니다. 배포 환경에서는 설정해 주세요.");
    }
    let state = Arc::new(AppState::new(load_token().map(zentra::Client::new), load_default_device_id(), db.clone(), origins));
    match &state.zentra {
        Some(client) => {
            tokio::spawn(collector::run(client.clone(), state.default_device_id.clone(), db.clone(), state.store.clone()));
        }
        None => eprintln!("경고: ZENTRA_API_TOKEN 또는 {KEY_FILE}이 비어 있어 데이터를 수집하지 않습니다."),
    }
    if let Some(db) = db {
        tokio::spawn(auth::maintenance(db, state.clone()));
    }

    let static_dir = std::env::var("STATIC_DIR").unwrap_or_else(|_| "static".into());
    let app = router(state, &static_dir);

    let port = std::env::var("PORT").unwrap_or_else(|_| "8080".into());
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}"))
        .await
        .expect("포트 바인딩 실패");
    println!("listening on :{port}");
    axum::serve(listener, app).await.expect("서버 오류");
}

/// API 라우터 전체. 상태를 바꾸는 요청은 CSRF 확인을 거치고, 본문은 16KB까지 받는다(사진 올리기만 2.2MB).
/// 로그인이 필요한 응답은 캐시하지 않는다.
fn router(state: Arc<AppState>, static_dir: &str) -> Router {
    let private = Router::new()
        .route("/api/auth/login", post(account::login))
        .route("/api/auth/logout", post(account::logout))
        .route("/api/auth/me", get(account::me))
        .route("/api/auth/password", post(account::change_password))
        .route("/api/admin/teachers", get(account::list_teachers).post(account::create_teacher))
        .route("/api/admin/teachers/{id}/reset", post(account::reset_teacher))
        .route("/api/admin/teachers/{id}/disabled", post(account::set_disabled))
        .route("/api/admin/audit", get(account::audit_log))
        .route("/api/teacher/classes", get(classes::list_classes).post(classes::create_class))
        .route("/api/teacher/classes/{id}", get(classes::get_class))
        .route("/api/teacher/classes/{id}/active", post(classes::set_active))
        .route("/api/teacher/classes/{id}/delete-data", post(classes::delete_class_data))
        .route("/api/teacher/classes/{id}/export", get(classes::export_csv))
        .route("/api/teacher/submissions/{id}/delete", post(classes::delete_submission))
        .route("/api/teacher/classes/{id}/photos", get(photos::class_photos))
        .route("/api/teacher/photos/{id}/image", get(photos::teacher_image))
        .route("/api/teacher/photos/{id}/delete", post(photos::delete_photo))
        .route("/api/teacher/reports", get(report::teacher_list))
        .route("/api/teacher/reports/{month}", get(report::teacher_get).post(report::teacher_save))
        .route("/api/teacher/equipment", get(equipment::list).post(equipment::create))
        .route("/api/learn/join", post(classes::join))
        .route("/api/learn/leave", post(classes::leave))
        .route("/api/learn/me", get(classes::student_me))
        .route("/api/learn/day", get(classes::day))
        .route("/api/learn/journal", get(classes::my_journals).post(classes::submit_journal))
        // 사진 올리기만 본문 한도를 크게 둔다(안쪽 레이어가 바깥의 16KB 한도를 덮어쓴다).
        .route(
            "/api/learn/photos",
            get(photos::my_photos).post(photos::upload).layer(DefaultBodyLimit::max(photos::UPLOAD_BODY_LIMIT)),
        )
        .route("/api/learn/photos/{id}/image", get(photos::my_image))
        .layer(SetResponseHeaderLayer::overriding(header::CACHE_CONTROL, HeaderValue::from_static("no-store")));
    let app = Router::new()
        .route("/api/status", get(status))
        .route("/api/dashboard", get(dashboard))
        .route("/api/reports", get(report::list_published))
        .route("/api/reports/{month}", get(report::get_published))
        .route("/api/equipment/latest", get(equipment::latest))
        .merge(private)
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), auth::csrf))
        .fallback_service(ServeDir::new(static_dir))
        .with_state(state);
    with_security_headers(app)
}

/// 외부 자원 없이 같은 출처만 허용한다(글꼴도 직접 제공). 인라인 스크립트·스타일 금지.
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; \
connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'";

/// 정적 파일·404·오류 응답까지 모든 응답에 보안 헤더를 붙인다(라우터 전체를 감싸는 레이어).
/// `CSP_REPORT_ONLY=1`이면 CSP를 차단 없이 보고만 한다(새 화면을 처음 배포할 때 확인용).
fn with_security_headers(app: Router) -> Router {
    let csp_header = if std::env::var("CSP_REPORT_ONLY").as_deref() == Ok("1") {
        header::CONTENT_SECURITY_POLICY_REPORT_ONLY
    } else {
        header::CONTENT_SECURITY_POLICY
    };
    let headers = [
        (csp_header, CSP),
        // up.railway.app 하위 도메인이라 includeSubDomains·preload는 넣지 않는다.
        (header::STRICT_TRANSPORT_SECURITY, "max-age=31536000"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::HeaderName::from_static("permissions-policy"), "camera=(), microphone=(), geolocation=(), payment=()"),
        (header::HeaderName::from_static("cross-origin-opener-policy"), "same-origin"),
    ];
    headers.into_iter().fold(app, |app, (name, value)| {
        app.layer(SetResponseHeaderLayer::if_not_present(name, HeaderValue::from_static(value)))
    })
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
            "database": state.db.is_some(),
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

fn error(code: StatusCode, msg: &str) -> Response {
    json_response(code, json!({ "error": msg }))
}

fn json_response(code: StatusCode, body: serde_json::Value) -> Response {
    (code, Json(body)).into_response()
}
