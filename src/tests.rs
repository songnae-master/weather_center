//! 보안 통합 테스트. 실제 PostgreSQL이 있어야 한다:
//! `DATABASE_URL=... cargo test -- --include-ignored`
//! 각 테스트는 `#[sqlx::test]`가 만든 빈 DB에서 돈다.

use std::sync::Arc;

use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::{auth, router, AppState};

const ORIGIN: &str = "https://wc.test";
const PW: &str = "correct-horse-1";

fn app(pool: PgPool) -> Router {
    router(Arc::new(AppState::new(None, None, Some(pool), vec![ORIGIN.into()])), "static")
}

struct Res {
    status: StatusCode,
    body: Value,
    cookie: Option<String>,
}

async fn call(app: &Router, method: &str, path: &str, cookie: Option<&str>, body: Option<Value>) -> Res {
    let mut req = Request::builder().method(method).uri(path).header(header::ORIGIN, ORIGIN);
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    let req = match body {
        Some(b) => req.header(header::CONTENT_TYPE, "application/json").body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .unwrap();
    send(app, req).await
}

async fn send(app: &Router, req: Request<Body>) -> Res {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    // "이름=값; Path=..." 에서 "이름=값"만 쓴다.
    let cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::to_string);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Res { status, body, cookie }
}

async fn add_teacher(pool: &PgPool, email: &str, admin: bool, must_change: bool) -> i64 {
    let hash = auth::hash_password(PW.into()).await;
    sqlx::query_scalar(
        "INSERT INTO teachers (email, name, password_hash, role, must_change_pw) VALUES ($1, $1, $2, $3, $4) RETURNING id",
    )
    .bind(email)
    .bind(hash)
    .bind(if admin { "admin" } else { "teacher" })
    .bind(must_change)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn login(app: &Router, email: &str) -> String {
    let r = call(app, "POST", "/api/auth/login", None, Some(json!({ "email": email, "password": PW }))).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    r.cookie.unwrap()
}

async fn new_class(app: &Router, teacher: &str) -> (i64, String) {
    let r = call(app, "POST", "/api/teacher/classes", Some(teacher), Some(json!({ "title": "1학년 3반", "kind": "freesem" }))).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    (r.body["id"].as_i64().unwrap(), r.body["join_code"].as_str().unwrap().to_string())
}

async fn join(app: &Router, code: &str, group: i64) -> Res {
    call(app, "POST", "/api/learn/join", None, Some(json!({ "code": code, "group_no": group }))).await
}

fn journal(date: &str) -> Value {
    json!({ "date": date, "sky": "few", "cloud": "cumulus", "cloud_note": "", "observation": "바람이 셌다",
            "forecast": { "weather": "clear", "max_temp": 4.5 } })
}

fn today() -> String {
    crate::api::kst_date(crate::api::unix_now()).to_string()
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn teacher_cannot_touch_other_teachers_class(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    add_teacher(&pool, "b@school.kr", false, false).await;
    add_teacher(&pool, "admin@school.kr", true, false).await;
    let (a, b, admin) = (login(&app, "a@school.kr").await, login(&app, "b@school.kr").await, login(&app, "admin@school.kr").await);
    let (id, code) = new_class(&app, &a).await;
    let s = join(&app, &code, 1).await.cookie.unwrap();
    let sub = call(&app, "POST", "/api/learn/journal", Some(&s), Some(journal(&today()))).await;
    let sub_id = sub.body["id"].as_i64().unwrap();

    for (m, p, body) in [
        ("GET", format!("/api/teacher/classes/{id}"), None),
        ("GET", format!("/api/teacher/classes/{id}/export"), None),
        ("POST", format!("/api/teacher/classes/{id}/delete-data"), Some(json!({}))),
        ("POST", format!("/api/teacher/classes/{id}/active"), Some(json!({ "active": false }))),
        ("POST", format!("/api/teacher/submissions/{sub_id}/delete"), Some(json!({}))),
    ] {
        assert_eq!(call(&app, m, &p, Some(&b), body).await.status, StatusCode::NOT_FOUND, "{m} {p}");
    }
    let list = call(&app, "GET", "/api/teacher/classes", Some(&b), None).await;
    assert_eq!(list.body["classes"], json!([]));
    // 주인과 관리자는 볼 수 있다.
    assert_eq!(call(&app, "GET", &format!("/api/teacher/classes/{id}"), Some(&a), None).await.status, StatusCode::OK);
    let view = call(&app, "GET", &format!("/api/teacher/classes/{id}"), Some(&admin), None).await;
    assert_eq!(view.body["submissions"].as_array().unwrap().len(), 1);
    // 일반 교사는 관리자 API를 못 쓴다.
    assert_eq!(call(&app, "GET", "/api/admin/teachers", Some(&a), None).await.status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn student_session_is_not_a_teacher_session(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    let t = login(&app, "a@school.kr").await;
    let (_, code) = new_class(&app, &t).await;
    let s = join(&app, &code, 2).await.cookie.unwrap();
    assert_eq!(call(&app, "GET", "/api/teacher/classes", Some(&s), None).await.status, StatusCode::UNAUTHORIZED);
    // 학생 토큰을 교사 쿠키 이름으로 보내도 통하지 않는다.
    let token = s.split_once('=').unwrap().1;
    let forged = format!("{}={token}", auth::TEACHER_COOKIE);
    assert_eq!(call(&app, "GET", "/api/teacher/classes", Some(&forged), None).await.status, StatusCode::UNAUTHORIZED);
    // 교사 세션으로 학생 API도 안 된다.
    assert_eq!(call(&app, "GET", "/api/learn/me", Some(&t), None).await.status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn student_submits_only_to_own_class(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    add_teacher(&pool, "b@school.kr", false, false).await;
    let (a, b) = (login(&app, "a@school.kr").await, login(&app, "b@school.kr").await);
    let (class_a, code_a) = new_class(&app, &a).await;
    let (class_b, _) = new_class(&app, &b).await;
    let s = join(&app, &code_a, 3).await.cookie.unwrap();

    // 본문에 수업 번호를 넣어도 받지 않는다.
    let mut forged = journal(&today());
    forged["class_id"] = json!(class_b);
    assert_eq!(call(&app, "POST", "/api/learn/journal", Some(&s), Some(forged)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(call(&app, "POST", "/api/learn/journal", Some(&s), Some(journal(&today()))).await.status, StatusCode::OK);

    let count = |id: i64| {
        let pool = pool.clone();
        async move { sqlx::query_scalar::<_, i64>("SELECT count(*) FROM submissions WHERE class_id = $1").bind(id).fetch_one(&pool).await.unwrap() }
    };
    assert_eq!((count(class_a).await, count(class_b).await), (1, 0));
    // 다른 모둠 일지는 보이지 않는다.
    let other = join(&app, &code_a, 4).await.cookie.unwrap();
    let mine = call(&app, "GET", "/api/learn/journal", Some(&other), None).await;
    assert_eq!(mine.body["submissions"], json!([]));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn closed_class_and_disabled_teacher_lose_sessions(pool: PgPool) {
    let app = app(pool.clone());
    let a_id = add_teacher(&pool, "a@school.kr", false, false).await;
    add_teacher(&pool, "admin@school.kr", true, false).await;
    let (a, admin) = (login(&app, "a@school.kr").await, login(&app, "admin@school.kr").await);
    let (id, code) = new_class(&app, &a).await;
    let s = join(&app, &code, 1).await.cookie.unwrap();
    assert_eq!(call(&app, "GET", "/api/learn/me", Some(&s), None).await.status, StatusCode::OK);

    let r = call(&app, "POST", &format!("/api/teacher/classes/{id}/active"), Some(&a), Some(json!({ "active": false }))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(call(&app, "GET", "/api/learn/me", Some(&s), None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(join(&app, &code, 1).await.status, StatusCode::BAD_REQUEST);
    // 다시 열면 새 코드가 나오고 옛 코드는 쓸 수 없다.
    let r = call(&app, "POST", &format!("/api/teacher/classes/{id}/active"), Some(&a), Some(json!({ "active": true }))).await;
    let new_code = r.body["join_code"].as_str().unwrap();
    assert_ne!(new_code, code);
    assert_eq!(join(&app, &code, 1).await.status, StatusCode::BAD_REQUEST);
    assert_eq!(join(&app, new_code, 1).await.status, StatusCode::OK);

    let r = call(&app, "POST", &format!("/api/admin/teachers/{a_id}/disabled"), Some(&admin), Some(json!({ "disabled": true }))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(call(&app, "GET", "/api/teacher/classes", Some(&a), None).await.status, StatusCode::UNAUTHORIZED);
    let relogin = call(&app, "POST", "/api/auth/login", None, Some(json!({ "email": "a@school.kr", "password": PW }))).await;
    assert_eq!(relogin.status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn logout_and_password_change_revoke_tokens(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    let first = login(&app, "a@school.kr").await;
    let second = login(&app, "a@school.kr").await;
    assert_eq!(call(&app, "POST", "/api/auth/logout", Some(&first), Some(json!({}))).await.status, StatusCode::OK);
    assert_eq!(call(&app, "GET", "/api/auth/me", Some(&first), None).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, "GET", "/api/auth/me", Some(&second), None).await.status, StatusCode::OK);

    let third = login(&app, "a@school.kr").await;
    let r = call(&app, "POST", "/api/auth/password", Some(&second), Some(json!({ "current": PW, "new": "another-pass-2" }))).await;
    assert_eq!(r.status, StatusCode::OK);
    let fresh = r.cookie.unwrap();
    // 바꾼 세션도 포함해 예전 토큰은 모두 끊긴다.
    for old in [&second, &third] {
        assert_eq!(call(&app, "GET", "/api/auth/me", Some(old), None).await.status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(call(&app, "GET", "/api/auth/me", Some(&fresh), None).await.status, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn temporary_password_must_be_changed_first(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "new@school.kr", false, true).await;
    let t = login(&app, "new@school.kr").await;
    let r = call(&app, "GET", "/api/teacher/classes", Some(&t), None).await;
    assert_eq!((r.status, r.body["code"].as_str()), (StatusCode::FORBIDDEN, Some("must_change_pw")));
    assert_eq!(call(&app, "GET", "/api/auth/me", Some(&t), None).await.body["must_change_pw"], json!(true));
    let short = call(&app, "POST", "/api/auth/password", Some(&t), Some(json!({ "current": PW, "new": "short" }))).await;
    assert_eq!(short.status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn csrf_and_content_type_are_enforced(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    let body = json!({ "email": "a@school.kr", "password": PW }).to_string();
    let base = || Request::builder().method("POST").uri("/api/auth/login");

    let no_origin = base().header(header::CONTENT_TYPE, "application/json").body(Body::from(body.clone())).unwrap();
    assert_eq!(send(&app, no_origin).await.status, StatusCode::FORBIDDEN);
    let evil = base().header(header::ORIGIN, "https://evil.example").header(header::CONTENT_TYPE, "application/json").body(Body::from(body.clone())).unwrap();
    assert_eq!(send(&app, evil).await.status, StatusCode::FORBIDDEN);
    let form = base().header(header::ORIGIN, ORIGIN).header(header::CONTENT_TYPE, "text/plain").body(Body::from(body.clone())).unwrap();
    assert_eq!(send(&app, form).await.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let same = base().header("sec-fetch-site", "same-origin").header(header::CONTENT_TYPE, "application/json").body(Body::from(body)).unwrap();
    assert_eq!(send(&app, same).await.status, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn only_failures_count_toward_join_limit(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    let t = login(&app, "a@school.kr").await;
    let (_, code) = new_class(&app, &t).await;
    // 같은 IP(학교 NAT)에서 40명이 입장해도 막히지 않는다.
    for i in 0..40 {
        assert_eq!(join(&app, &code, i % 8 + 1).await.status, StatusCode::OK, "student {i}");
    }
    // 형식이 틀린 코드는 한도에 세지 않는다.
    for _ in 0..auth::JOIN_IP.limit + 10 {
        assert_eq!(join(&app, "x", 1).await.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(join(&app, &code, 1).await.status, StatusCode::OK);
    for _ in 0..auth::JOIN_IP.limit {
        assert_eq!(join(&app, "ZZZZZZZZ", 1).await.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(join(&app, &code, 1).await.status, StatusCode::TOO_MANY_REQUESTS);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn login_failures_lock_the_email(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    let bad = |email: &str| json!({ "email": email, "password": "wrong-password" });
    let unknown = call(&app, "POST", "/api/auth/login", None, Some(bad("nobody@school.kr"))).await;
    let wrong = call(&app, "POST", "/api/auth/login", None, Some(bad("a@school.kr"))).await;
    // 없는 계정과 틀린 비밀번호는 같은 응답이다.
    assert_eq!((unknown.status, &unknown.body), (wrong.status, &wrong.body));
    for _ in 1..auth::LOGIN_EMAIL.limit {
        call(&app, "POST", "/api/auth/login", None, Some(bad("a@school.kr"))).await;
    }
    let locked = call(&app, "POST", "/api/auth/login", None, Some(json!({ "email": "a@school.kr", "password": PW }))).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
    // 공격자가 틀려도 다른 곳(IP)의 진짜 교사는 로그인할 수 있다.
    let req = Request::builder()
        .method("POST")
        .uri("/api/auth/login")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-real-ip", "203.0.113.7")
        .body(Body::from(json!({ "email": "a@school.kr", "password": PW }).to_string()))
        .unwrap();
    assert_eq!(send(&app, req).await.status, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn malformed_and_oversized_payloads_are_rejected(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    let t = login(&app, "a@school.kr").await;
    let (id, code) = new_class(&app, &t).await;
    let s = join(&app, &code, 1).await.cookie.unwrap();

    let mut long = journal(&today());
    long["observation"] = json!("가".repeat(501));
    assert_eq!(call(&app, "POST", "/api/learn/journal", Some(&s), Some(long)).await.status, StatusCode::BAD_REQUEST);
    let mut wrong_enum = journal(&today());
    wrong_enum["sky"] = json!("<script>");
    assert_eq!(call(&app, "POST", "/api/learn/journal", Some(&s), Some(wrong_enum)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let mut huge = journal(&today());
    huge["observation"] = json!("a".repeat(20 * 1024));
    assert_eq!(call(&app, "POST", "/api/learn/journal", Some(&s), Some(huge)).await.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(call(&app, "POST", "/api/learn/join", None, Some(json!({ "code": code, "group_no": 9 }))).await.status, StatusCode::BAD_REQUEST);

    // CSV는 수식을 무력화하고 BOM으로 시작한다.
    let mut formula = journal(&today());
    formula["observation"] = json!("=HYPERLINK(\"http://x\")");
    assert_eq!(call(&app, "POST", "/api/learn/journal", Some(&s), Some(formula)).await.status, StatusCode::OK);
    let req = Request::builder().uri(format!("/api/teacher/classes/{id}/export")).header(header::COOKIE, &t).body(Body::empty()).unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
    let csv = String::from_utf8(axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap();
    assert!(csv.starts_with('\u{feff}'));
    assert!(csv.contains("\"'=HYPERLINK(\"\"http://x\"\")\""), "{csv}");
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn reports_are_public_only_when_published(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    add_teacher(&pool, "admin@school.kr", true, false).await;
    let (teacher, t) = (login(&app, "a@school.kr").await, login(&app, "admin@school.kr").await);
    assert_eq!(call(&app, "GET", "/api/reports/2026-12", None, None).await.status, StatusCode::NOT_FOUND);
    let save = |status: &'static str| json!({ "comment": "<img src=x onerror=alert(1)>", "status": status });
    assert_eq!(call(&app, "POST", "/api/teacher/reports/2026-12", Some(&teacher), Some(save("draft"))).await.status, StatusCode::OK);
    assert_eq!(call(&app, "GET", "/api/reports/2026-12", None, None).await.status, StatusCode::NOT_FOUND);
    // 일반 교사는 게시할 수 없다.
    assert_eq!(call(&app, "POST", "/api/teacher/reports/2026-12", Some(&teacher), Some(save("published"))).await.status, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, "POST", "/api/teacher/reports/2026-12", Some(&t), Some(save("published"))).await.status, StatusCode::OK);
    let r = call(&app, "GET", "/api/reports/2026-12", None, None).await;
    assert_eq!(r.status, StatusCode::OK);
    // 코멘트는 그대로 저장하고, 화면이 textContent로만 출력한다.
    assert_eq!(r.body["comment"], json!("<img src=x onerror=alert(1)>"));
    assert_eq!(call(&app, "GET", "/api/reports", None, None).await.body["reports"][0]["month"], json!("2026-12"));
    // 게시된 글은 일반 교사가 고치거나 내릴 수 없다.
    assert_eq!(call(&app, "POST", "/api/teacher/reports/2026-12", Some(&teacher), Some(save("draft"))).await.status, StatusCode::FORBIDDEN);
    // 범위 밖의 달은 편집할 수 없다.
    assert_eq!(call(&app, "POST", "/api/teacher/reports/2020-01", Some(&t), Some(save("draft"))).await.status, StatusCode::NOT_FOUND);
    // 학생·익명은 편집 API를 못 쓴다.
    assert_eq!(call(&app, "POST", "/api/teacher/reports/2026-12", None, Some(save("draft"))).await.status, StatusCode::UNAUTHORIZED);
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= c.len() { A[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

async fn get_raw(app: &Router, path: &str, cookie: &str) -> (StatusCode, Vec<u8>) {
    let req = Request::builder().uri(path).header(header::COOKIE, cookie).body(Body::empty()).unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    (status, axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec())
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "DATABASE_URL 필요"]
async fn photos_drop_metadata_and_stay_in_group(pool: PgPool) {
    let app = app(pool.clone());
    add_teacher(&pool, "a@school.kr", false, false).await;
    add_teacher(&pool, "b@school.kr", false, false).await;
    let (a, b) = (login(&app, "a@school.kr").await, login(&app, "b@school.kr").await);
    let (id, code) = new_class(&app, &a).await;
    let g1 = join(&app, &code, 1).await.cookie.unwrap();
    let g2 = join(&app, &code, 2).await.cookie.unwrap();

    // 60KB짜리 ICC(APP2) 구간을 붙여 16KB 본문 한도를 넘는 사진도 받는지 본다.
    let mut jpeg = crate::photos::tests::sample_jpeg(1600, 1200);
    let mut icc = vec![0xFF, 0xE2, 0xEA, 0x62];
    icc.extend(std::iter::repeat(b'I').take(0xEA62 - 2));
    jpeg.splice(2..2, icc);
    let settings = json!({ "taken_at": "2026-12-09T21:30", "exposure_time": 2.0, "f_number": 1.8, "iso": 800, "flash": false });
    let body = json!({ "kind": "night_sky", "caption": "오리온자리", "settings": settings, "image": base64(&jpeg) });
    let up = call(&app, "POST", "/api/learn/photos", Some(&g1), Some(body.clone())).await;
    assert_eq!(up.status, StatusCode::OK, "{:?}", up.body);
    let pid = up.body["id"].as_i64().unwrap();

    // 허용하지 않은 메타데이터 항목, JPEG가 아닌 자료는 거절한다.
    let mut gps = body.clone();
    gps["settings"]["gps_latitude"] = json!(37.888);
    assert_eq!(call(&app, "POST", "/api/learn/photos", Some(&g1), Some(gps)).await.status, StatusCode::UNPROCESSABLE_ENTITY);
    let mut png = body.clone();
    png["image"] = json!(base64(b"\x89PNG\r\n\x1a\n0000"));
    assert_eq!(call(&app, "POST", "/api/learn/photos", Some(&g1), Some(png)).await.status, StatusCode::BAD_REQUEST);
    // 일지는 여전히 16KB 한도
    let mut huge = journal(&today());
    huge["observation"] = json!("a".repeat(20 * 1024));
    assert_eq!(call(&app, "POST", "/api/learn/journal", Some(&g1), Some(huge)).await.status, StatusCode::PAYLOAD_TOO_LARGE);

    let mine = call(&app, "GET", "/api/learn/photos", Some(&g1), None).await;
    assert_eq!(mine.body["photos"][0]["settings"]["iso"], 800);
    assert_eq!(mine.body["photos"][0]["width"], 1600);
    let (status, img) = get_raw(&app, &format!("/api/learn/photos/{pid}/image"), &g1).await;
    assert_eq!(status, StatusCode::OK);
    assert!(img.starts_with(&[0xFF, 0xD8]) && img.len() < 1000, "메타데이터 구간이 지워져야 한다: {}", img.len());
    for bad in [&b"Exif"[..], b"GPS", b"SEFT", b"IIII"] {
        assert!(!img.windows(bad.len()).any(|w| w == bad));
    }
    // 다른 모둠·다른 교사는 볼 수 없다.
    assert_eq!(call(&app, "GET", "/api/learn/photos", Some(&g2), None).await.body["photos"], json!([]));
    assert_eq!(get_raw(&app, &format!("/api/learn/photos/{pid}/image"), &g2).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get_raw(&app, &format!("/api/teacher/photos/{pid}/image"), &b).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "GET", &format!("/api/teacher/classes/{id}/photos"), Some(&b), None).await.status, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "POST", &format!("/api/teacher/photos/{pid}/delete"), Some(&b), Some(json!({}))).await.status, StatusCode::NOT_FOUND);
    // 학생 세션으로 교사 사진 API를 쓸 수 없다.
    assert_eq!(get_raw(&app, &format!("/api/teacher/photos/{pid}/image"), &g1).await.0, StatusCode::UNAUTHORIZED);

    // 담당 교사는 보고 지울 수 있다.
    assert_eq!(call(&app, "GET", &format!("/api/teacher/classes/{id}/photos"), Some(&a), None).await.body["photos"].as_array().unwrap().len(), 1);
    assert_eq!(get_raw(&app, &format!("/api/teacher/photos/{pid}/image"), &a).await.0, StatusCode::OK);
    assert_eq!(call(&app, "POST", &format!("/api/teacher/photos/{pid}/delete"), Some(&a), Some(json!({}))).await.status, StatusCode::OK);
    assert_eq!(call(&app, "GET", "/api/learn/photos", Some(&g1), None).await.body["photos"], json!([]));
}
