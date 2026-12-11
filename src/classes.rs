//! 수업(수업코드)과 자유학기 '꼬마 기상관측소' 관측 일지.
//!
//! 교사는 자기 수업만 다룬다(관리자는 전체). 학생은 수업코드로 들어와 모둠(1~8)·번호로만 제출한다.
//! 학생의 수업은 언제나 세션에서 가져오고 요청 본문에서 받지 않는다.

use std::{collections::BTreeMap, sync::Arc};

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    api::{clean_text, kst_date, kst_datetime, parse_date, school_year_end, unix_now, ApiError, ApiResult},
    auth::{self, Student, Teacher},
    report::{self, DayStats, RAIN_DAY_MM},
    AppState,
};

const MAX_CLASSES_PER_TEACHER: i64 = 50;
const MAX_SUBMISSIONS_PER_CLASS: i64 = 3000;
const JOURNAL: &str = "journal";
/// 예보 최고기온이 실제와 이만큼 안이면 맞힌 것으로 본다.
const TEMP_HIT: f64 = 2.0;

/* ---------- 일지 형식 ---------- */

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Sky {
    Clear,
    Few,
    Many,
    Overcast,
    Rain,
    Snow,
}

impl Sky {
    fn label(self) -> &'static str {
        match self {
            Sky::Clear => "맑음",
            Sky::Few => "구름 조금",
            Sky::Many => "구름 많음",
            Sky::Overcast => "흐림",
            Sky::Rain => "비",
            Sky::Snow => "눈",
        }
    }
    fn wet(self) -> bool {
        matches!(self, Sky::Rain | Sky::Snow)
    }
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Cloud {
    None,
    Cumulus,
    Stratus,
    Cirrus,
    Cumulonimbus,
    Nimbostratus,
    Unsure,
}

impl Cloud {
    fn label(self) -> &'static str {
        match self {
            Cloud::None => "구름 없음",
            Cloud::Cumulus => "적운(뭉게구름)",
            Cloud::Stratus => "층운(안개구름)",
            Cloud::Cirrus => "권운(새털구름)",
            Cloud::Cumulonimbus => "적란운(소나기구름)",
            Cloud::Nimbostratus => "난층운(비구름)",
            Cloud::Unsure => "잘 모르겠음",
        }
    }
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Forecast {
    pub weather: Sky,
    pub max_temp: f64,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub date: String,
    pub sky: Sky,
    pub cloud: Cloud,
    #[serde(default)]
    pub cloud_note: String,
    #[serde(default)]
    pub observation: String,
    pub forecast: Forecast,
}

impl Journal {
    /// 글자 수·범위를 확인하고 정리한 값을 돌려준다. 관측일은 오늘부터 7일 전까지.
    fn validate(mut self, today: NaiveDate) -> ApiResult<Self> {
        let date = parse_date(&self.date)?;
        if date > today || (today - date).num_days() > 7 {
            return Err(ApiError::bad("관측일은 오늘부터 7일 전까지 고를 수 있어요."));
        }
        self.date = date.to_string();
        self.cloud_note = clean_text(&self.cloud_note, "구름 설명", 200, false)?;
        self.observation = clean_text(&self.observation, "관찰 글", 500, false)?;
        let t = self.forecast.max_temp;
        if !t.is_finite() || !(-30.0..=45.0).contains(&t) {
            return Err(ApiError::bad("예보 최고기온은 -30~45°C 사이로 적어 주세요."));
        }
        self.forecast.max_temp = (t * 10.0).round() / 10.0;
        Ok(self)
    }

    fn target(&self) -> Option<NaiveDate> {
        parse_date(&self.date).ok()?.succ_opt()
    }
}

/// 다음 날 실측과 비교한 예보 채점 결과
#[derive(Serialize, Debug, PartialEq)]
pub struct Score {
    /// pending: 아직 그날이 안 끝남, no_data: 관측 자료 부족, scored: 채점됨
    pub status: &'static str,
    pub target: Option<String>,
    pub actual_max: Option<f64>,
    pub actual_precip: Option<f64>,
    pub temp_hit: Option<bool>,
    pub rain_hit: Option<bool>,
}

pub fn score(f: &Forecast, target: NaiveDate, today: NaiveDate, actual: Option<&DayStats>) -> Score {
    let mut s = Score { status: "pending", target: Some(target.to_string()), actual_max: None, actual_precip: None, temp_hit: None, rain_hit: None };
    if target >= today {
        return s;
    }
    let Some(a) = actual.filter(|a| a.coverage >= 50.0) else {
        s.status = "no_data";
        return s;
    };
    s.status = "scored";
    s.actual_max = a.max_temp;
    s.actual_precip = Some(a.precip);
    s.temp_hit = a.max_temp.map(|m| (f.max_temp - m).abs() <= TEMP_HIT);
    s.rain_hit = Some(f.weather.wet() == (a.precip >= RAIN_DAY_MM));
    s
}

struct Submission {
    id: i64,
    group_no: i16,
    student_no: Option<i16>,
    journal: Journal,
    created_at: i64,
}

async fn load_journals(state: &AppState, class_id: i64, group: Option<i16>, limit: i64) -> ApiResult<Vec<Submission>> {
    let rows: Vec<(i64, i16, Option<i16>, sqlx::types::Json<Journal>, i64)> = sqlx::query_as(
        "SELECT id, group_no, student_no, payload, extract(epoch FROM created_at)::bigint
         FROM submissions WHERE class_id = $1 AND activity = $2 AND ($3::smallint IS NULL OR group_no = $3)
         ORDER BY created_at DESC LIMIT $4",
    )
    .bind(class_id)
    .bind(JOURNAL)
    .bind(group)
    .bind(limit)
    .fetch_all(state.db()?)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, group_no, student_no, j, created_at)| Submission { id, group_no, student_no, journal: j.0, created_at })
        .collect())
}

/// 제출물마다 채점 결과를 붙인다. 같은 날짜 통계는 한 번만 읽는다.
async fn scores(state: &AppState, subs: &[Submission]) -> ApiResult<BTreeMap<i64, Score>> {
    let today = kst_date(unix_now());
    let mut cache: BTreeMap<NaiveDate, Option<DayStats>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for s in subs {
        let Some(target) = s.journal.target() else { continue };
        if target < today && !cache.contains_key(&target) {
            cache.insert(target, report::day_stats(state, target).await?);
        }
        let actual = cache.get(&target).and_then(|d| d.as_ref());
        out.insert(s.id, score(&s.journal.forecast, target, today, actual));
    }
    Ok(out)
}

fn submission_json(s: &Submission, score: Option<&Score>) -> Value {
    json!({
        "id": s.id,
        "group_no": s.group_no,
        "student_no": s.student_no,
        "created_at": s.created_at,
        "journal": s.journal,
        "score": score,
    })
}

/* ---------- 교사: 수업 관리 ---------- */

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Freesem,
    Club,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewClassIn {
    title: String,
    kind: Kind,
}

pub async fn create_class(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Json(body): Json<NewClassIn>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    let title = clean_text(&body.title, "수업 이름", 60, true)?.replace('\n', " ");
    let kind = match body.kind {
        Kind::Freesem => "freesem",
        Kind::Club => "club",
    };
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM classes WHERE teacher_id = $1 AND active")
        .bind(t.id)
        .fetch_one(db)
        .await?;
    if count >= MAX_CLASSES_PER_TEACHER {
        return Err(ApiError::bad("열려 있는 수업이 너무 많습니다. 끝난 수업을 닫아 주세요."));
    }
    // 코드가 겹치면(확률은 매우 낮다) 다시 만든다.
    for _ in 0..5 {
        let code = auth::random_string(auth::CODE_ALPHABET, 8);
        let id: Option<i64> = sqlx::query_scalar(
            "INSERT INTO classes (teacher_id, title, kind, join_code, expires_at)
             VALUES ($1, $2, $3, $4, to_timestamp($5)) ON CONFLICT (join_code) DO NOTHING RETURNING id",
        )
        .bind(t.id)
        .bind(&title)
        .bind(kind)
        .bind(&code)
        .bind(school_year_end(unix_now()))
        .fetch_optional(db)
        .await?;
        if let Some(id) = id {
            auth::audit(db, t.id, "class.create", &id.to_string()).await;
            return Ok(Json(json!({ "id": id, "join_code": code })));
        }
    }
    Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "수업코드를 만들지 못했습니다. 다시 해 주세요."))
}

pub async fn list_classes(State(state): State<Arc<AppState>>, Teacher(t): Teacher) -> ApiResult<Json<Value>> {
    let rows: Vec<(i64, String, String, String, bool, i64, String, i64, i64)> = sqlx::query_as(
        "SELECT c.id, c.title, c.kind, c.join_code, c.active, extract(epoch FROM c.expires_at)::bigint, t.name,
                (SELECT count(*) FROM submissions s WHERE s.class_id = c.id),
                (SELECT count(*) FROM photos p WHERE p.class_id = c.id)
         FROM classes c JOIN teachers t ON t.id = c.teacher_id
         WHERE $1 OR c.teacher_id = $2 ORDER BY c.active DESC, c.id DESC",
    )
    .bind(t.admin)
    .bind(t.id)
    .fetch_all(state.db()?)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, title, kind, code, active, expires, owner, n, photos)| {
            json!({ "id": id, "title": title, "kind": kind, "join_code": code, "active": active, "expires_at": expires, "owner": owner, "submissions": n, "photos": photos })
        })
        .collect();
    Ok(Json(json!({ "classes": list })))
}

/// 교사 자신의 수업(관리자는 모든 수업)만 찾는다. 남의 수업은 없는 것과 같은 404.
pub async fn owned_class(state: &AppState, t: &auth::PendingTeacher, id: i64) -> ApiResult<(String, String, String, bool, i64)> {
    sqlx::query_as(
        "SELECT title, kind, join_code, active, extract(epoch FROM expires_at)::bigint
         FROM classes WHERE id = $1 AND ($2 OR teacher_id = $3)",
    )
    .bind(id)
    .bind(t.admin)
    .bind(t.id)
    .fetch_optional(state.db()?)
    .await?
    .ok_or_else(ApiError::not_found)
}

pub async fn get_class(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let (title, kind, code, active, expires) = owned_class(&state, &t, id).await?;
    let subs = load_journals(&state, id, None, 500).await?;
    let scores = scores(&state, &subs).await?;
    // 모둠별 예보 정확도
    let mut groups: BTreeMap<i16, (u32, u32, u32)> = BTreeMap::new();
    for s in &subs {
        let g = groups.entry(s.group_no).or_default();
        if let Some(sc) = scores.get(&s.id).filter(|sc| sc.status == "scored") {
            g.0 += 1;
            g.1 += u32::from(sc.temp_hit == Some(true));
            g.2 += u32::from(sc.rain_hit == Some(true));
        }
    }
    auth::audit(state.db()?, t.id, "class.view", &id.to_string()).await;
    Ok(Json(json!({
        "class": { "id": id, "title": title, "kind": kind, "join_code": code, "active": active, "expires_at": expires },
        "submissions": subs.iter().map(|s| submission_json(s, scores.get(&s.id))).collect::<Vec<_>>(),
        "groups": groups.into_iter().map(|(g, (n, th, rh))| json!({ "group_no": g, "scored": n, "temp_hits": th, "rain_hits": rh })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveIn {
    active: bool,
}

/// 수업을 닫으면 그 수업의 학생 세션을 모두 끊는다. 다시 열 때는 새 수업코드를 준다.
pub async fn set_active(
    State(state): State<Arc<AppState>>,
    Teacher(t): Teacher,
    Path(id): Path<i64>,
    Json(body): Json<ActiveIn>,
) -> ApiResult<Json<Value>> {
    owned_class(&state, &t, id).await?;
    let db = state.db()?;
    let mut tx = db.begin().await?;
    let code = if body.active {
        let code = auth::random_string(auth::CODE_ALPHABET, 8);
        sqlx::query("UPDATE classes SET active = true, join_code = $2, expires_at = greatest(expires_at, to_timestamp($3)) WHERE id = $1")
            .bind(id)
            .bind(&code)
            .bind(school_year_end(unix_now()))
            .execute(&mut *tx)
            .await?;
        Some(code)
    } else {
        sqlx::query("UPDATE classes SET active = false WHERE id = $1").bind(id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM student_sessions WHERE class_id = $1").bind(id).execute(&mut *tx).await?;
        None
    };
    tx.commit().await?;
    auth::audit(db, t.id, if body.active { "class.open" } else { "class.close" }, &id.to_string()).await;
    Ok(Json(json!({ "ok": true, "join_code": code })))
}

/// 수업의 제출물(일지·사진)을 모두 지운다(수업 자체와 수업코드는 남는다).
pub async fn delete_class_data(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    owned_class(&state, &t, id).await?;
    let db = state.db()?;
    let mut tx = db.begin().await?;
    let n = sqlx::query("DELETE FROM submissions WHERE class_id = $1").bind(id).execute(&mut *tx).await?.rows_affected();
    let p = sqlx::query("DELETE FROM photos WHERE class_id = $1").bind(id).execute(&mut *tx).await?.rows_affected();
    tx.commit().await?;
    auth::audit(db, t.id, "class.delete_data", &format!("{id}:{n}:{p}")).await;
    Ok(Json(json!({ "deleted": n, "photos_deleted": p })))
}

pub async fn delete_submission(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    let n = sqlx::query(
        "DELETE FROM submissions s USING classes c
         WHERE s.id = $1 AND c.id = s.class_id AND ($2 OR c.teacher_id = $3)",
    )
    .bind(id)
    .bind(t.admin)
    .bind(t.id)
    .execute(db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    auth::audit(db, t.id, "submission.delete", &id.to_string()).await;
    Ok(Json(json!({ "ok": true })))
}

/// 엑셀에서 수식으로 실행되지 않도록 `= + - @ 탭 CR`로 시작하는 값(숫자 제외) 앞에 `'`를 붙이고, CSV 규칙대로 감싼다.
pub fn csv_field(s: &str) -> String {
    let s: String = s.chars().filter(|c| !crate::api::is_format_char(*c)).collect();
    let s = s.as_str();
    let formula = s.starts_with(['=', '+', '-', '@', '\t', '\r']) && s.parse::<f64>().is_err();
    let s = if formula { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

fn opt<T: ToString>(v: Option<T>) -> String {
    v.map(|v| v.to_string()).unwrap_or_default()
}

fn yes_no(v: Option<bool>) -> String {
    v.map(|b| if b { "O" } else { "X" }.to_string()).unwrap_or_default()
}

pub async fn export_csv(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Path(id): Path<i64>) -> ApiResult<Response> {
    owned_class(&state, &t, id).await?;
    let subs = load_journals(&state, id, None, MAX_SUBMISSIONS_PER_CLASS).await?;
    let scores = scores(&state, &subs).await?;
    let header_row = [
        "제출시각", "모둠", "번호", "관측일", "하늘", "구름", "구름 설명", "관찰", "예보 날씨", "예보 최고기온", "실제 최고기온", "실제 강수(mm)",
        "기온 맞힘", "비 맞힘",
    ];
    // 엑셀이 UTF-8로 읽도록 BOM을 붙인다.
    let mut out = String::from("\u{feff}");
    out += &header_row.join(",");
    out += "\r\n";
    for s in subs.iter().rev() {
        let j = &s.journal;
        let sc = scores.get(&s.id);
        let cells = [
            kst_datetime(s.created_at),
            s.group_no.to_string(),
            opt(s.student_no),
            j.date.clone(),
            j.sky.label().into(),
            j.cloud.label().into(),
            j.cloud_note.clone(),
            j.observation.clone(),
            j.forecast.weather.label().into(),
            j.forecast.max_temp.to_string(),
            opt(sc.and_then(|s| s.actual_max)),
            opt(sc.and_then(|s| s.actual_precip)),
            yes_no(sc.and_then(|s| s.temp_hit)),
            yes_no(sc.and_then(|s| s.rain_hit)),
        ];
        out += &cells.iter().map(|c| csv_field(c)).collect::<Vec<_>>().join(",");
        out += "\r\n";
    }
    auth::audit(state.db()?, t.id, "class.export", &id.to_string()).await;
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"class-{id}-journal.csv\"")),
        ],
        out,
    )
        .into_response())
}

/* ---------- 학생 ---------- */

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JoinIn {
    code: String,
    group_no: i16,
    #[serde(default)]
    student_no: Option<i16>,
}

pub async fn join(State(state): State<Arc<AppState>>, headers: HeaderMap, Json(body): Json<JoinIn>) -> ApiResult<Response> {
    let db = state.db()?;
    let ip = auth::client_ip(&headers);
    let (ip_key, ok_key) = (format!("join-ip:{ip}"), format!("join-ok:{ip}"));
    if let Some(secs) = [ip_key.as_str(), ok_key.as_str()].iter().find_map(|k| state.limiter.blocked(k)) {
        return Err(ApiError::too_many(secs));
    }
    if !(1..=8).contains(&body.group_no) || body.student_no.is_some_and(|n| !(1..=40).contains(&n)) {
        return Err(ApiError::bad("모둠은 1~8, 번호는 1~40 중에서 골라 주세요."));
    }
    let bad_code = || ApiError::bad("수업코드가 맞지 않거나 수업이 닫혀 있어요.");
    let code: String = body.code.trim().to_uppercase().chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    // 형식이 틀린 코드는 DB를 보지 않고, 실패로도 세지 않는다(남이 일부러 보내 입장을 막지 못하게).
    if code.len() != 8 || !code.bytes().all(|b| auth::CODE_ALPHABET.contains(&b)) {
        return Err(bad_code());
    }
    let class: Option<(i64, String)> =
        sqlx::query_as("SELECT id, title FROM classes WHERE join_code = $1 AND active AND expires_at > now()")
            .bind(&code)
            .fetch_optional(db)
            .await?;
    let Some((class_id, title)) = class else {
        state.limiter.record(&ip_key, auth::JOIN_IP);
        return Err(bad_code());
    };
    state.limiter.record(&ok_key, auth::JOIN_OK_IP);
    let token = auth::new_token();
    sqlx::query(
        "INSERT INTO student_sessions (token_hash, class_id, group_no, student_no, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
    )
    .bind(auth::token_hash(&token))
    .bind(class_id)
    .bind(body.group_no)
    .bind(body.student_no)
    .bind(auth::STUDENT_TTL as f64)
    .execute(db)
    .await?;
    Ok((
        [auth::set_cookie(auth::STUDENT_COOKIE, &token, auth::STUDENT_TTL)],
        Json(json!({ "class_title": title, "group_no": body.group_no, "student_no": body.student_no })),
    )
        .into_response())
}

pub async fn leave(State(state): State<Arc<AppState>>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = auth::read_cookie(&headers, auth::STUDENT_COOKIE) {
        sqlx::query("DELETE FROM student_sessions WHERE token_hash = $1").bind(auth::token_hash(token)).execute(state.db()?).await?;
    }
    Ok(([auth::clear_cookie(auth::STUDENT_COOKIE)], Json(json!({ "ok": true }))).into_response())
}

pub async fn student_me(s: Student) -> Json<Value> {
    Json(json!({ "class_title": s.class_title, "group_no": s.group_no, "student_no": s.student_no }))
}

#[derive(Deserialize)]
pub struct DayQuery {
    date: String,
}

/// 관측 일지 자동 채우기: 그날의 최고·최저기온, 강수, 풍향, 일사
pub async fn day(State(state): State<Arc<AppState>>, _s: Student, Query(q): Query<DayQuery>) -> ApiResult<Json<Value>> {
    let date = parse_date(&q.date)?;
    Ok(Json(json!({ "date": date.to_string(), "stats": report::day_stats(&state, date).await? })))
}

pub async fn submit_journal(State(state): State<Arc<AppState>>, s: Student, Json(body): Json<Journal>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    let key = format!("submit:{}:{}", s.class_id, s.group_no);
    if let Some(secs) = state.limiter.blocked(&key) {
        return Err(ApiError::too_many(secs));
    }
    let journal = body.validate(kst_date(unix_now()))?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM submissions WHERE class_id = $1").bind(s.class_id).fetch_one(db).await?;
    if count >= MAX_SUBMISSIONS_PER_CLASS {
        return Err(ApiError::bad("이 수업의 제출 수가 가득 찼어요. 선생님께 알려 주세요."));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO submissions (class_id, activity, group_no, student_no, payload) VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(s.class_id)
    .bind(JOURNAL)
    .bind(s.group_no)
    .bind(s.student_no)
    .bind(sqlx::types::Json(&journal))
    .fetch_one(db)
    .await?;
    state.limiter.record(&key, auth::SUBMIT);
    Ok(Json(json!({ "id": id })))
}

/// 우리 모둠의 일지와 예보 결과
pub async fn my_journals(State(state): State<Arc<AppState>>, s: Student) -> ApiResult<Json<Value>> {
    let subs = load_journals(&state, s.class_id, Some(s.group_no), 60).await?;
    let scores = scores(&state, &subs).await?;
    Ok(Json(json!({ "submissions": subs.iter().map(|x| submission_json(x, scores.get(&x.id))).collect::<Vec<_>>() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn stats(max: f64, precip: f64, coverage: f64) -> DayStats {
        DayStats {
            date: "2026-12-09".into(),
            mean_temp: None,
            max_temp: Some(max),
            min_temp: None,
            precip,
            max_gust: None,
            solar_mj: 0.0,
            wind_dir: None,
            wind_dir_name: None,
            coverage,
        }
    }

    #[test]
    fn forecast_scoring() {
        let f = Forecast { weather: Sky::Rain, max_temp: 5.0 };
        let today = d("2026-12-10");
        assert_eq!(score(&f, d("2026-12-10"), today, None).status, "pending");
        assert_eq!(score(&f, d("2026-12-09"), today, None).status, "no_data");
        assert_eq!(score(&f, d("2026-12-09"), today, Some(&stats(6.0, 0.0, 30.0))).status, "no_data");
        let s = score(&f, d("2026-12-09"), today, Some(&stats(6.9, 3.0, 100.0)));
        assert_eq!((s.status, s.temp_hit, s.rain_hit), ("scored", Some(true), Some(true)));
        let s = score(&f, d("2026-12-09"), today, Some(&stats(7.5, 0.2, 100.0)));
        assert_eq!((s.temp_hit, s.rain_hit), (Some(false), Some(false)));
    }

    #[test]
    fn journal_validation() {
        let j = |date: &str, t: f64, obs: &str| Journal {
            date: date.into(),
            sky: Sky::Clear,
            cloud: Cloud::None,
            cloud_note: String::new(),
            observation: obs.into(),
            forecast: Forecast { weather: Sky::Clear, max_temp: t },
        };
        let today = d("2026-12-10");
        assert!(j("2026-12-10", 5.0, "맑음").validate(today).is_ok());
        assert!(j("2026-12-11", 5.0, "").validate(today).is_err());
        assert!(j("2026-12-01", 5.0, "").validate(today).is_err());
        assert!(j("2026-12-10", 60.0, "").validate(today).is_err());
        assert!(j("2026-12-10", f64::NAN, "").validate(today).is_err());
        assert!(j("2026-12-10", 5.0, &"가".repeat(501)).validate(today).is_err());
        // 모르는 필드는 거절한다.
        let extra = r#"{"date":"2026-12-10","sky":"clear","cloud":"none","forecast":{"weather":"rain","max_temp":3},"class_id":9}"#;
        assert!(serde_json::from_str::<Journal>(extra).is_err());
        assert!(serde_json::from_str::<Journal>(r#"{"date":"2026-12-10","sky":"sunny","cloud":"none","forecast":{"weather":"rain","max_temp":3}}"#).is_err());
    }

    #[test]
    fn csv_escapes_formulas_and_quotes() {
        assert_eq!(csv_field("=1+1"), "'=1+1");
        assert_eq!(csv_field("-2.5"), "-2.5");
        assert_eq!(csv_field("-2+3"), "'-2+3");
        assert_eq!(csv_field("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("줄\n바꿈"), "\"줄\n바꿈\"");
        assert_eq!(csv_field("보통"), "보통");
        assert_eq!(csv_field("\u{FEFF}=1+1"), "'=1+1");
    }
}
