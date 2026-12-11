//! 교사 로그인·학생 수업코드 세션, CSRF 확인, 요청 제한, 관리자 생성과 정리 작업.
//!
//! 쿠키에는 무작위 토큰을, DB에는 그 SHA-256만 둔다. 교사 `__Host-wc_t`(8시간), 학생 `__Host-wc_s`(2시간).
//! 설계 근거는 docs/threat-model.md.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{FromRequestParts, Request, State},
    http::{header, request::Parts, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::{
    api::{ApiError, ApiResult},
    AppState,
};

pub const TEACHER_COOKIE: &str = "__Host-wc_t";
pub const STUDENT_COOKIE: &str = "__Host-wc_s";
pub const TEACHER_TTL: i64 = 8 * 3600;
pub const STUDENT_TTL: i64 = 2 * 3600;
pub const TEMP_PW_TTL: i64 = 72 * 3600;
pub const MIN_PASSWORD: usize = 10;
pub const MAX_PASSWORD: usize = 128;

/// 헷갈리는 글자(I, L, O, 0, 1)를 뺀 31자. 수업코드 8자면 약 8.5×10¹¹ 경우다.
pub const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const TEMP_PW_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZabcdefghjkmnpqrstuvwxyz23456789";

/* ---------- 토큰·비밀번호 ---------- */

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("운영체제 난수 생성 실패");
    b
}

/// 치우침 없이 알파벳에서 고른다(나머지 연산이 고르게 떨어지는 바이트만 쓴다).
pub fn random_string(alphabet: &[u8], len: usize) -> String {
    let limit = 256 - 256 % alphabet.len();
    let mut out = String::with_capacity(len);
    while out.len() < len {
        for b in random_bytes::<32>() {
            if (b as usize) < limit && out.len() < len {
                out.push(alphabet[b as usize % alphabet.len()] as char);
            }
        }
    }
    out
}

pub fn temp_password() -> String {
    random_string(TEMP_PW_ALPHABET, 12)
}

/// 쿠키에 넣을 토큰(64자 16진수)
pub fn new_token() -> String {
    random_bytes::<32>().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

fn hash_sync(password: &str) -> String {
    let salt = SaltString::encode_b64(&random_bytes::<16>()).expect("salt");
    Argon2::default().hash_password(password.as_bytes(), &salt).expect("argon2").to_string()
}

/// argon2 계산은 한 번에 19MiB를 쓴다. 로그인 폭주로 메모리가 바닥나지 않도록 동시에 4개까지만 돌린다.
static ARGON_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// argon2id 해시. CPU를 오래 쓰므로 블로킹 스레드에서 돌린다.
pub async fn hash_password(password: String) -> String {
    let _slot = ARGON_SLOTS.acquire().await.expect("semaphore");
    tokio::task::spawn_blocking(move || hash_sync(&password)).await.expect("hash task")
}

/// `hash`가 없으면(없는 계정) 가짜 해시로 같은 시간을 들인 뒤 false를 돌려준다.
pub async fn verify_password(password: String, hash: Option<String>) -> bool {
    let _slot = ARGON_SLOTS.acquire().await.expect("semaphore");
    tokio::task::spawn_blocking(move || {
        static DUMMY: OnceLock<String> = OnceLock::new();
        let real = hash.is_some();
        let hash = hash.unwrap_or_else(|| DUMMY.get_or_init(|| hash_sync(&new_token())).clone());
        let ok = PasswordHash::new(&hash)
            .map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
            .unwrap_or(false);
        real && ok
    })
    .await
    .unwrap_or(false)
}

pub fn check_new_password(pw: &str) -> ApiResult<()> {
    let n = pw.chars().count();
    if n < MIN_PASSWORD || n > MAX_PASSWORD {
        return Err(ApiError::bad(format!("비밀번호는 {MIN_PASSWORD}자 이상 {MAX_PASSWORD}자 이하로 정해 주세요.")));
    }
    Ok(())
}

/* ---------- 쿠키 ---------- */

pub fn read_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn set_cookie(name: &str, token: &str, max_age: i64) -> (header::HeaderName, HeaderValue) {
    let v = format!("{name}={token}; Path=/; Max-Age={max_age}; HttpOnly; Secure; SameSite=Strict");
    (header::SET_COOKIE, HeaderValue::from_str(&v).expect("cookie"))
}

pub fn clear_cookie(name: &str) -> (header::HeaderName, HeaderValue) {
    set_cookie(name, "", 0)
}

/* ---------- 세션 추출기 ---------- */

/// 로그인한 교사(임시 비밀번호 상태 포함). 비밀번호 변경·로그아웃·내 정보에만 쓴다.
pub struct PendingTeacher {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub admin: bool,
    pub must_change_pw: bool,
}

/// 비밀번호를 바꾼 교사. 대부분의 교사 API는 이것을 요구한다.
pub struct Teacher(pub PendingTeacher);

/// 관리자
pub struct Admin(pub PendingTeacher);

pub struct Student {
    pub class_id: i64,
    pub class_title: String,
    pub group_no: i16,
    pub student_no: Option<i16>,
}

impl AppState {
    pub fn db(&self) -> ApiResult<&PgPool> {
        self.db.as_ref().ok_or_else(ApiError::no_db)
    }
}

impl FromRequestParts<Arc<AppState>> for PendingTeacher {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let db = state.db()?;
        let token = read_cookie(&parts.headers, TEACHER_COOKIE).ok_or_else(ApiError::unauthorized)?;
        let hash = token_hash(token);
        let row: Option<(i64, String, String, String, bool)> = sqlx::query_as(
            "SELECT t.id, t.email, t.name, t.role, t.must_change_pw
             FROM sessions s JOIN teachers t ON t.id = s.teacher_id
             WHERE s.token_hash = $1 AND s.expires_at > now() AND NOT t.disabled
               AND NOT (t.must_change_pw AND t.temp_pw_expires_at IS NOT NULL AND t.temp_pw_expires_at <= now())",
        )
        .bind(&hash)
        .fetch_optional(db)
        .await?;
        let (id, email, name, role, must_change_pw) = row.ok_or_else(ApiError::unauthorized)?;
        Ok(Self { id, email, name, admin: role == "admin", must_change_pw })
    }
}

impl FromRequestParts<Arc<AppState>> for Teacher {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let t = PendingTeacher::from_request_parts(parts, state).await?;
        if t.must_change_pw {
            return Err(ApiError::forbidden("비밀번호를 먼저 바꿔 주세요.").with_code("must_change_pw"));
        }
        Ok(Self(t))
    }
}

impl FromRequestParts<Arc<AppState>> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let Teacher(t) = Teacher::from_request_parts(parts, state).await?;
        if !t.admin {
            return Err(ApiError::forbidden("관리자만 할 수 있습니다."));
        }
        Ok(Self(t))
    }
}

impl FromRequestParts<Arc<AppState>> for Student {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let db = state.db()?;
        let token = read_cookie(&parts.headers, STUDENT_COOKIE)
            .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "수업코드로 먼저 들어와 주세요."))?;
        let hash = token_hash(token);
        let row: Option<(i64, String, i16, Option<i16>)> = sqlx::query_as(
            "SELECT c.id, c.title, s.group_no, s.student_no
             FROM student_sessions s JOIN classes c ON c.id = s.class_id
             WHERE s.token_hash = $1 AND s.expires_at > now() AND c.active AND c.expires_at > now()",
        )
        .bind(&hash)
        .fetch_optional(db)
        .await?;
        let (class_id, class_title, group_no, student_no) =
            row.ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "수업 시간이 끝났거나 수업이 닫혔어요. 수업코드로 다시 들어와 주세요."))?;
        Ok(Self { class_id, class_title, group_no, student_no })
    }
}

pub async fn audit(db: &PgPool, actor: i64, action: &str, target: &str) {
    let r = sqlx::query("INSERT INTO audit_log (actor_teacher_id, action, target) VALUES ($1, $2, $3)")
        .bind(actor)
        .bind(action)
        .bind(target)
        .execute(db)
        .await;
    if let Err(e) = r {
        eprintln!("감사 기록 실패({action}): {e}");
    }
}

/* ---------- CSRF ---------- */

/// 상태를 바꾸는 요청은 같은 출처의 JSON만 받는다.
/// `Origin`이 허용 목록(`PUBLIC_ORIGIN`, 없으면 요청의 Host)과 같아야 하고,
/// `Origin`이 없으면 `Sec-Fetch-Site: same-origin`일 때만 허용한다.
pub async fn csrf(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(req).await;
    }
    if !origin_allowed(req.headers(), &state.origins) {
        return ApiError::forbidden("허용되지 않은 출처의 요청입니다.").into_response();
    }
    if !is_json(req.headers()) {
        return ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "JSON 요청만 받습니다.").into_response();
    }
    next.run(req).await
}

fn origin_allowed(h: &HeaderMap, allowed: &[String]) -> bool {
    let get = |name| h.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    match get(header::ORIGIN) {
        Some(origin) if allowed.is_empty() => {
            get(header::HOST).is_some_and(|host| origin == format!("https://{host}") || origin == format!("http://{host}"))
        }
        Some(origin) => allowed.iter().any(|a| a == origin),
        None => get(header::HeaderName::from_static("sec-fetch-site")) == Some("same-origin"),
    }
}

fn is_json(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
}

/// 요청 제한용 접속 IP. Railway 엣지는 클라이언트가 보낸 `X-Real-IP`·`X-Forwarded-For`를 버리고
/// `X-Real-IP`에 실제 접속 IP를 넣는다(2026-12-10 배포 환경에서 위조 시험으로 확인).
/// `X-Forwarded-For`의 맨 뒤는 요청마다 바뀌는 Railway 내부 홉이라 쓰지 않는다.
/// IPv6는 한 가입자가 /64를 통째로 받으므로 앞 64비트로 묶는다.
pub fn client_ip(h: &HeaderMap) -> String {
    let Some(raw) = h.get("x-real-ip").and_then(|v| v.to_str().ok()).map(str::trim).filter(|s| !s.is_empty()) else {
        return "direct".into();
    };
    match raw.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(v6)) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        Ok(ip) => ip.to_string(),
        Err(_) => "invalid".into(),
    }
}

/* ---------- 요청 제한 (메모리, 인스턴스 1개 전제) ---------- */

#[derive(Clone, Copy)]
pub struct Rule {
    pub limit: u32,
    pub window: Duration,
    /// true면 한도를 넘을 때마다 대기 시간을 두 배로 늘린다(30초부터 15분까지).
    pub backoff: bool,
}

/// 학교 NAT 뒤 학생들이 IP 하나를 함께 쓰므로 로그인·입장은 실패만 센다.
/// 로그인은 (이메일, IP)별로 잠근다. 이메일만으로 잠그면 남이 일부러 틀려서 그 교사를 계속 막을 수 있다.
pub const LOGIN_EMAIL: Rule = Rule { limit: 5, window: Duration::from_secs(3600), backoff: true };
pub const LOGIN_IP: Rule = Rule { limit: 100, window: Duration::from_secs(900), backoff: false };
/// 수업코드는 31⁸가지라 IP별 한도만으로 추측할 수 없다. 전체 한도는 두지 않는다(남이 학교 전체 입장을 막지 못하게).
/// 형식이 틀린 코드는 세지 않는다.
pub const JOIN_IP: Rule = Rule { limit: 100, window: Duration::from_secs(600), backoff: false };
/// 입장 성공(새 학생 세션)도 IP별로 센다. 한 반 40명이 몇 번 다시 들어와도 넉넉한 값
pub const JOIN_OK_IP: Rule = Rule { limit: 600, window: Duration::from_secs(600), backoff: false };
/// 제출은 성공도 센다. 다시 입장해도 초기화되지 않도록 (수업, 모둠) 단위다.
pub const SUBMIT: Rule = Rule { limit: 60, window: Duration::from_secs(3600), backoff: false };
/// 사진 올리기. 한 장이 크므로 (수업, 모둠)마다 시간당 20장까지
pub const PHOTO: Rule = Rule { limit: 20, window: Duration::from_secs(3600), backoff: false };

struct Bucket {
    count: u32,
    start: Instant,
    until: Option<Instant>,
}

#[derive(Default)]
pub struct Limiter {
    buckets: Mutex<HashMap<String, Bucket>>,
}

impl Limiter {
    /// 막혀 있으면 남은 초를 돌려준다.
    pub fn blocked(&self, key: &str) -> Option<u64> {
        let now = Instant::now();
        let map = self.buckets.lock().unwrap();
        map.get(key).and_then(|b| b.until).filter(|u| *u > now).map(|u| (u - now).as_secs().max(1))
    }

    pub fn record(&self, key: &str, rule: Rule) {
        let now = Instant::now();
        let mut map = self.buckets.lock().unwrap();
        let b = map.entry(key.to_string()).or_insert(Bucket { count: 0, start: now, until: None });
        if now.duration_since(b.start) > rule.window && b.until.is_none_or(|u| u <= now) {
            *b = Bucket { count: 0, start: now, until: None };
        }
        b.count += 1;
        if b.count >= rule.limit {
            let wait = if rule.backoff {
                Duration::from_secs((30u64 << (b.count - rule.limit).min(5)).min(900))
            } else {
                rule.window.saturating_sub(now.duration_since(b.start))
            };
            b.until = Some(now + wait);
        }
    }

    /// `record`한 한 번을 되돌린다(검증 전에 미리 센 시도가 성공했을 때).
    pub fn forgive(&self, key: &str, rule: Rule) {
        let mut map = self.buckets.lock().unwrap();
        if let Some(b) = map.get_mut(key) {
            b.count = b.count.saturating_sub(1);
            if b.count < rule.limit {
                b.until = None;
            }
        }
    }

    pub fn clear(&self, key: &str) {
        self.buckets.lock().unwrap().remove(key);
    }

    /// 창이 지나고 막힘도 풀린 버킷을 지운다.
    pub fn prune(&self) {
        let now = Instant::now();
        self.buckets
            .lock()
            .unwrap()
            .retain(|_, b| b.until.is_some_and(|u| u > now) || now.duration_since(b.start) < Duration::from_secs(3600));
    }
}

/* ---------- 관리자 생성·정리 작업 ---------- */

/// 관리자가 한 명도 없을 때만 `ADMIN_EMAIL`·`ADMIN_BOOTSTRAP_PASSWORD`로 만든다.
/// 비밀번호를 잊었으면 `ADMIN_RESET`에 오늘 날짜(KST, `YYYY-MM-DD`)를 넣고 재시작한다.
/// 재설정은 그날 한 번만 되고, 이미 관리자인 계정에만 한다(일반 교사를 관리자로 올리지 않는다).
/// 이 비밀번호도 임시 비밀번호처럼 72시간 안에 바꿔야 한다. 비밀번호는 로그에 남기지 않는다.
pub async fn bootstrap_admin(db: &PgPool) -> Result<(), sqlx::Error> {
    let env = |k| std::env::var(k).ok().map(|v: String| v.trim().to_string()).filter(|v| !v.is_empty());
    let (Some(email), Some(password)) = (env("ADMIN_EMAIL"), env("ADMIN_BOOTSTRAP_PASSWORD")) else {
        return Ok(());
    };
    let email = email.to_lowercase();
    if check_new_password(&password).is_err() {
        eprintln!("경고: ADMIN_BOOTSTRAP_PASSWORD가 {MIN_PASSWORD}자보다 짧아 관리자를 만들지 않습니다.");
        return Ok(());
    }
    let admins: i64 = sqlx::query_scalar("SELECT count(*) FROM teachers WHERE role = 'admin' AND NOT disabled")
        .fetch_one(db)
        .await?;
    let now = crate::api::unix_now();
    let today = crate::api::kst_date(now);
    let reset = env("ADMIN_RESET").is_some_and(|v| v == today.to_string());
    if admins > 0 && !reset {
        println!("안내: 관리자가 이미 있어 ADMIN_BOOTSTRAP_PASSWORD를 쓰지 않습니다. Railway 변수에서 지워 주세요.");
        return Ok(());
    }
    if reset {
        let done: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM audit_log WHERE action = 'admin.reset' AND target = $1 AND at >= to_timestamp($2))",
        )
        .bind(&email)
        .bind(crate::api::kst_midnight(today))
        .fetch_one(db)
        .await?;
        if done {
            println!("안내: 오늘 이미 관리자 비밀번호를 재설정했습니다. ADMIN_RESET을 지워 주세요.");
            return Ok(());
        }
    }
    let hash = hash_password(password).await;
    // 이미 있는 이메일은 관리자일 때만 고친다.
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO teachers (email, name, password_hash, role, must_change_pw, temp_pw_expires_at)
         VALUES ($1, '관리자', $2, 'admin', true, now() + make_interval(secs => $3))
         ON CONFLICT (email) DO UPDATE SET password_hash = EXCLUDED.password_hash, must_change_pw = true,
             temp_pw_expires_at = EXCLUDED.temp_pw_expires_at, disabled = false
         WHERE teachers.role = 'admin'
         RETURNING id",
    )
    .bind(&email)
    .bind(&hash)
    .bind(TEMP_PW_TTL as f64)
    .fetch_optional(db)
    .await?;
    let Some(id) = id else {
        eprintln!("경고: ADMIN_EMAIL이 일반 교사 계정이라 관리자로 바꾸지 않았습니다.");
        return Ok(());
    };
    sqlx::query("DELETE FROM sessions WHERE teacher_id = $1").bind(id).execute(db).await?;
    audit(db, id, if reset { "admin.reset" } else { "admin.bootstrap" }, &email).await;
    println!(
        "관리자 계정을 {}했습니다. 72시간 안에 로그인해 비밀번호를 바꾼 뒤 Railway 변수를 지워 주세요.",
        if reset { "재설정" } else { "생성" }
    );
    Ok(())
}

/// 만료된 세션과 보존 기간이 지난 수업 데이터를 지운다.
/// 수업은 학년도 끝(`expires_at`)에서 `DATA_RETENTION_DAYS`(기본 180일)가 지나면 제출물과 함께 삭제한다.
pub async fn cleanup(db: &PgPool, retention_days: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM sessions WHERE expires_at <= now()").execute(db).await?;
    sqlx::query("DELETE FROM student_sessions WHERE expires_at <= now()").execute(db).await?;
    let removed = sqlx::query("DELETE FROM classes WHERE expires_at + make_interval(days => $1::int) <= now()")
        .bind(retention_days as i32)
        .execute(db)
        .await?
        .rows_affected();
    if removed > 0 {
        println!("보존 기간이 지난 수업 {removed}개와 제출물을 삭제했습니다.");
    }
    Ok(())
}

pub async fn maintenance(db: PgPool, state: Arc<AppState>) {
    let retention_days = std::env::var("DATA_RETENTION_DAYS").ok().and_then(|v| v.parse().ok()).unwrap_or(180);
    loop {
        match crate::db::migrate(&db).await {
            Ok(()) => break,
            Err(e) => {
                eprintln!("DB 마이그레이션 실패, 2분 뒤 다시 시도: {e}");
                tokio::time::sleep(Duration::from_secs(120)).await;
            }
        }
    }
    if let Err(e) = bootstrap_admin(&db).await {
        eprintln!("관리자 생성 실패: {e}");
    }
    loop {
        if let Err(e) = cleanup(&db, retention_days).await {
            eprintln!("정리 작업 실패: {e}");
        }
        state.limiter.prune();
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_use_alphabet() {
        let c = random_string(CODE_ALPHABET, 8);
        assert_eq!(c.len(), 8);
        assert!(c.bytes().all(|b| CODE_ALPHABET.contains(&b)));
        assert_eq!(CODE_ALPHABET.len(), 31);
        assert_ne!(new_token(), new_token());
        assert_eq!(new_token().len(), 64);
    }

    #[test]
    fn cookie_parsing_requires_token_shape() {
        let tok = new_token();
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, format!("a=1; {TEACHER_COOKIE}={tok}; b=2").parse().unwrap());
        assert_eq!(read_cookie(&h, TEACHER_COOKIE), Some(tok.as_str()));
        assert_eq!(read_cookie(&h, STUDENT_COOKIE), None);
        h.insert(header::COOKIE, format!("{TEACHER_COOKIE}=short").parse().unwrap());
        assert_eq!(read_cookie(&h, TEACHER_COOKIE), None);
    }

    #[test]
    fn origin_rules() {
        let allowed = vec!["https://weathercenter.up.railway.app".to_string()];
        let mut h = HeaderMap::new();
        assert!(!origin_allowed(&h, &allowed));
        h.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert!(origin_allowed(&h, &allowed));
        h.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!origin_allowed(&h, &allowed));
        h.insert(header::ORIGIN, "https://weathercenter.up.railway.app".parse().unwrap());
        assert!(origin_allowed(&h, &allowed));
        // 허용 목록이 없으면 Host와 비교한다.
        h.insert(header::HOST, "localhost:8080".parse().unwrap());
        h.insert(header::ORIGIN, "http://localhost:8080".parse().unwrap());
        assert!(origin_allowed(&h, &[]));
        h.insert(header::ORIGIN, "http://evil.example".parse().unwrap());
        assert!(!origin_allowed(&h, &[]));
    }

    #[test]
    fn json_content_type() {
        let mut h = HeaderMap::new();
        assert!(!is_json(&h));
        h.insert(header::CONTENT_TYPE, "application/json; charset=utf-8".parse().unwrap());
        assert!(is_json(&h));
        h.insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
        assert!(!is_json(&h));
    }

    #[test]
    fn client_ip_uses_real_ip_header() {
        let mut h = HeaderMap::new();
        assert_eq!(client_ip(&h), "direct");
        // X-Forwarded-For는 쓰지 않는다.
        h.insert("x-forwarded-for", "1.2.3.4, 10.0.0.1".parse().unwrap());
        assert_eq!(client_ip(&h), "direct");
        h.insert("x-real-ip", "203.0.113.9".parse().unwrap());
        assert_eq!(client_ip(&h), "203.0.113.9");
        h.insert("x-real-ip", "2001:db8:1:2:aaaa::1".parse().unwrap());
        assert_eq!(client_ip(&h), "2001:db8:1:2::/64");
        h.insert("x-real-ip", "not-an-ip".parse().unwrap());
        assert_eq!(client_ip(&h), "invalid");
    }

    #[test]
    fn limiter_blocks_after_limit_and_backs_off() {
        let l = Limiter::default();
        for _ in 0..4 {
            l.record("k", LOGIN_EMAIL);
        }
        assert_eq!(l.blocked("k"), None);
        l.record("k", LOGIN_EMAIL);
        let first = l.blocked("k").unwrap();
        assert!((29..=30).contains(&first));
        l.record("k", LOGIN_EMAIL);
        assert!(l.blocked("k").unwrap() > 50);
        l.clear("k");
        assert_eq!(l.blocked("k"), None);
        for _ in 0..5 {
            l.record("k", LOGIN_EMAIL);
        }
        assert!(l.blocked("k").is_some());
        l.forgive("k", LOGIN_EMAIL);
        assert_eq!(l.blocked("k"), None);
    }

    #[tokio::test]
    async fn password_roundtrip() {
        let h = hash_password("correct horse".into()).await;
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("correct horse".into(), Some(h.clone())).await);
        assert!(!verify_password("wrong".into(), Some(h)).await);
        assert!(!verify_password("x".into(), None).await);
    }
}
