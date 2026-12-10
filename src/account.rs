//! 교사 로그인·로그아웃·비밀번호 변경과 관리자의 교사 계정 관리.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    api::{clean_text, unix_now, ApiError, ApiResult},
    auth::{self, Admin, PendingTeacher},
    AppState,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginIn {
    email: String,
    password: String,
}

pub async fn login(State(state): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<LoginIn>) -> ApiResult<Response> {
    let db = state.db()?;
    let email = body.email.trim().to_lowercase();
    if email.len() > 254 || body.password.len() > auth::MAX_PASSWORD * 4 {
        return Err(ApiError::bad("이메일 또는 비밀번호가 너무 깁니다."));
    }
    auth::diag_proxy_headers(&headers);
    let ip = auth::client_ip(&headers);
    let (email_key, ip_key) = (format!("login:{email}:{ip}"), format!("login-ip:{ip}"));
    if let Some(secs) = state.limiter.blocked(&email_key).or_else(|| state.limiter.blocked(&ip_key)) {
        return Err(ApiError::too_many(secs));
    }
    // 동시에 몰려온 요청이 모두 확인을 통과하지 않도록 검증 전에 먼저 센다. 성공하면 되돌린다.
    state.limiter.record(&email_key, auth::LOGIN_EMAIL);
    state.limiter.record(&ip_key, auth::LOGIN_IP);
    let row: Option<(i64, String, String, String, bool, Option<i64>, bool)> = sqlx::query_as(
        "SELECT id, name, password_hash, role, must_change_pw, extract(epoch FROM temp_pw_expires_at)::bigint, disabled
         FROM teachers WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(db)
    .await?;
    let ok = auth::verify_password(body.password, row.as_ref().map(|r| r.2.clone())).await;
    // 계정이 없거나, 비활성이거나, 비밀번호가 틀리면 같은 메시지를 준다.
    let Some((id, name, _, role, must_change_pw, temp_exp, false)) = row.filter(|_| ok) else {
        return Err(ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "이메일 또는 비밀번호가 맞지 않습니다."));
    };
    if must_change_pw && temp_exp.is_some_and(|t| t <= unix_now()) {
        return Err(ApiError::forbidden("임시 비밀번호가 만료되었습니다. 관리자에게 다시 발급해 달라고 하세요."));
    }
    state.limiter.clear(&email_key);
    state.limiter.forgive(&ip_key, auth::LOGIN_IP);
    let token = auth::new_token();
    sqlx::query("INSERT INTO sessions (token_hash, teacher_id, expires_at) VALUES ($1, $2, now() + make_interval(secs => $3))")
        .bind(auth::token_hash(&token))
        .bind(id)
        .bind(auth::TEACHER_TTL as f64)
        .execute(db)
        .await?;
    auth::audit(db, id, "login", &email).await;
    Ok((
        [auth::set_cookie(auth::TEACHER_COOKIE, &token, auth::TEACHER_TTL)],
        Json(json!({ "name": name, "email": email, "admin": role == "admin", "must_change_pw": must_change_pw })),
    )
        .into_response())
}

pub async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = auth::read_cookie(&headers, auth::TEACHER_COOKIE) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1").bind(auth::token_hash(token)).execute(state.db()?).await?;
    }
    Ok(([auth::clear_cookie(auth::TEACHER_COOKIE)], Json(json!({ "ok": true }))).into_response())
}

pub async fn me(t: PendingTeacher) -> Json<Value> {
    Json(json!({ "name": t.name, "email": t.email, "admin": t.admin, "must_change_pw": t.must_change_pw }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordIn {
    current: String,
    new: String,
}

/// 비밀번호를 바꾸면 그 교사의 다른 세션을 모두 끊고 새 세션을 준다.
pub async fn change_password(State(state): State<Arc<AppState>>, t: PendingTeacher, Json(body): Json<PasswordIn>) -> ApiResult<Response> {
    let db = state.db()?;
    let key = format!("pw:{}", t.id);
    if let Some(secs) = state.limiter.blocked(&key) {
        return Err(ApiError::too_many(secs));
    }
    auth::check_new_password(&body.new)?;
    if body.new == body.current {
        return Err(ApiError::bad("지금과 다른 비밀번호로 정해 주세요."));
    }
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM teachers WHERE id = $1").bind(t.id).fetch_one(db).await?;
    if !auth::verify_password(body.current, Some(hash)).await {
        state.limiter.record(&key, auth::LOGIN_EMAIL);
        return Err(ApiError::bad("지금 비밀번호가 맞지 않습니다."));
    }
    let new_hash = auth::hash_password(body.new).await;
    let token = auth::new_token();
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE teachers SET password_hash = $2, must_change_pw = false, temp_pw_expires_at = NULL WHERE id = $1")
        .bind(t.id)
        .bind(new_hash)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE teacher_id = $1").bind(t.id).execute(&mut *tx).await?;
    sqlx::query("INSERT INTO sessions (token_hash, teacher_id, expires_at) VALUES ($1, $2, now() + make_interval(secs => $3))")
        .bind(auth::token_hash(&token))
        .bind(t.id)
        .bind(auth::TEACHER_TTL as f64)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    auth::audit(db, t.id, "password.change", &t.email).await;
    Ok(([auth::set_cookie(auth::TEACHER_COOKIE, &token, auth::TEACHER_TTL)], Json(json!({ "ok": true }))).into_response())
}

/* ---------- 관리자 ---------- */

pub async fn list_teachers(State(state): State<Arc<AppState>>, Admin(_): Admin) -> ApiResult<Json<Value>> {
    let rows: Vec<(i64, String, String, String, bool, bool, i64)> = sqlx::query_as(
        "SELECT id, email, name, role, must_change_pw, disabled, extract(epoch FROM created_at)::bigint
         FROM teachers ORDER BY id",
    )
    .fetch_all(state.db()?)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, email, name, role, pending, disabled, created)| {
            json!({ "id": id, "email": email, "name": name, "admin": role == "admin", "pending": pending, "disabled": disabled, "created_at": created })
        })
        .collect();
    Ok(Json(json!({ "teachers": list })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTeacherIn {
    email: String,
    name: String,
}

fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    email.len() <= 254
        && !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && email.chars().all(|c| c.is_ascii_graphic() && c != '<' && c != '>' && c != '"')
}

/// 임시 비밀번호는 응답으로 한 번만 보여 준다(72시간 안에 첫 로그인해서 바꿔야 한다).
pub async fn create_teacher(State(state): State<Arc<AppState>>, Admin(a): Admin, Json(body): Json<NewTeacherIn>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    let email = body.email.trim().to_lowercase();
    if !valid_email(&email) {
        return Err(ApiError::bad("이메일 형식이 올바르지 않습니다."));
    }
    let name = clean_text(&body.name, "이름", 30, true)?;
    let temp = auth::temp_password();
    let hash = auth::hash_password(temp.clone()).await;
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO teachers (email, name, password_hash, role, must_change_pw, temp_pw_expires_at)
         VALUES ($1, $2, $3, 'teacher', true, now() + make_interval(secs => $4))
         ON CONFLICT (email) DO NOTHING RETURNING id",
    )
    .bind(&email)
    .bind(&name)
    .bind(hash)
    .bind(auth::TEMP_PW_TTL as f64)
    .fetch_optional(db)
    .await?;
    let id = id.ok_or_else(|| ApiError::bad("이미 등록된 이메일입니다."))?;
    auth::audit(db, a.id, "teacher.create", &format!("{id}:{email}")).await;
    Ok(Json(json!({ "id": id, "email": email, "temp_password": temp })))
}

pub async fn reset_teacher(State(state): State<Arc<AppState>>, Admin(a): Admin, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    if id == a.id {
        return Err(ApiError::bad("자기 비밀번호는 '비밀번호 바꾸기'에서 바꿔 주세요."));
    }
    let temp = auth::temp_password();
    let hash = auth::hash_password(temp.clone()).await;
    let mut tx = db.begin().await?;
    let n = sqlx::query(
        "UPDATE teachers SET password_hash = $2, must_change_pw = true, temp_pw_expires_at = now() + make_interval(secs => $3)
         WHERE id = $1",
    )
    .bind(id)
    .bind(hash)
    .bind(auth::TEMP_PW_TTL as f64)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    sqlx::query("DELETE FROM sessions WHERE teacher_id = $1").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    auth::audit(db, a.id, "teacher.reset", &id.to_string()).await;
    Ok(Json(json!({ "id": id, "temp_password": temp })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisableIn {
    disabled: bool,
}

pub async fn set_disabled(
    State(state): State<Arc<AppState>>,
    Admin(a): Admin,
    Path(id): Path<i64>,
    Json(body): Json<DisableIn>,
) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    if id == a.id {
        return Err(ApiError::bad("자기 계정은 비활성화할 수 없습니다."));
    }
    let mut tx = db.begin().await?;
    let n = sqlx::query("UPDATE teachers SET disabled = $2 WHERE id = $1")
        .bind(id)
        .bind(body.disabled)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    if body.disabled {
        sqlx::query("DELETE FROM sessions WHERE teacher_id = $1").bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    auth::audit(db, a.id, if body.disabled { "teacher.disable" } else { "teacher.enable" }, &id.to_string()).await;
    Ok(Json(json!({ "ok": true })))
}

/// 최근 감사 기록 200건
pub async fn audit_log(State(state): State<Arc<AppState>>, Admin(_): Admin) -> ApiResult<Json<Value>> {
    let rows: Vec<(Option<String>, String, String, i64)> = sqlx::query_as(
        "SELECT t.email, a.action, a.target, extract(epoch FROM a.at)::bigint
         FROM audit_log a LEFT JOIN teachers t ON t.id = a.actor_teacher_id ORDER BY a.id DESC LIMIT 200",
    )
    .fetch_all(state.db()?)
    .await?;
    let list: Vec<Value> = rows.into_iter().map(|(who, action, target, at)| json!({ "who": who, "action": action, "target": target, "at": at })).collect();
    Ok(Json(json!({ "entries": list })))
}

#[cfg(test)]
mod tests {
    use super::valid_email;

    #[test]
    fn email_shapes() {
        assert!(valid_email("teacher@ggm.goe.go.kr"));
        assert!(!valid_email("no-at"));
        assert!(!valid_email("a@b"));
        assert!(!valid_email("a b@c.kr"));
        assert!(!valid_email("<x>@c.kr"));
    }
}
