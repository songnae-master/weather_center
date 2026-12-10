//! 일별·월별 기상 통계와 월간 리포트.
//!
//! `measurements`에서 `error_code=0`인 값만 읽어 KST 날짜로 묶는다. 항목 이름은 `store::key_for`로 바꾼다.
//! 같은 달 통계는 10분 동안 메모리에 캐시한다(공개 API가 DB를 두드리지 않도록).

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    extract::{Path, State},
    Json,
};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    api::{clean_text, kst_date, kst_midnight, month_key, parse_month, unix_now, ApiError, ApiResult, DAY},
    auth::{self, Teacher},
    db,
    store::{self, Row},
    weather, zentra, AppState,
};

const CACHE_TTL: Duration = Duration::from_secs(600);
/// 5분 간격이면 하루 288개
const SAMPLES_PER_DAY: f64 = 288.0;
/// 이 이상 내린 날을 '비(눈)가 온 날'로 센다.
pub const RAIN_DAY_MM: f64 = 0.5;
/// 리포트를 만들 수 있는 첫 달
const FIRST_MONTH: (i32, u32) = (2026, 12);
/// 관측 시작일(KST). 관측 비율의 분모를 이날부터 센다.
const OBS_START: (i32, u32, u32) = (2026, 12, 8);

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DayStats {
    pub date: String,
    pub mean_temp: Option<f64>,
    pub max_temp: Option<f64>,
    pub min_temp: Option<f64>,
    pub precip: f64,
    pub max_gust: Option<f64>,
    pub solar_mj: f64,
    pub wind_dir: Option<f64>,
    pub wind_dir_name: Option<&'static str>,
    /// 기온 측정 개수 / 288 (%)
    pub coverage: f64,
}

/// 측정값을 KST 날짜별로 묶어 통계를 낸다.
pub fn daily(values: &[zentra::Value]) -> BTreeMap<NaiveDate, DayStats> {
    let mut rows: BTreeMap<i64, Row> = BTreeMap::new();
    for v in values {
        let (Some(val), Some(key)) = (v.value, store::key_for(&v.measurement)) else { continue };
        if v.error_code == 0 && val.is_finite() {
            rows.entry(v.timestamp).or_default().insert(key, val);
        }
    }
    let mut days: BTreeMap<NaiveDate, Vec<&Row>> = BTreeMap::new();
    for (ts, r) in &rows {
        days.entry(kst_date(*ts)).or_default().push(r);
    }
    days.into_iter()
        .map(|(date, rs)| {
            let get = |k: &'static str| rs.iter().filter_map(move |r| r.get(k).copied());
            let temps: Vec<f64> = get("air_temp").collect();
            let max_temp = get("max_air_temp").chain(get("air_temp")).fold(None, max_opt);
            let min_temp = get("min_air_temp").chain(get("air_temp")).fold(None, min_opt);
            let wind_dir = weather::mean_direction(
                rs.iter().filter(|r| r.get("wind_speed").is_some_and(|s| *s >= 0.3)).filter_map(|r| r.get("wind_dir").copied()),
            );
            let stats = DayStats {
                date: date.to_string(),
                mean_temp: mean(&temps).map(r1),
                max_temp: max_temp.map(r1),
                min_temp: min_temp.map(r1),
                precip: r1(get("precip").sum()),
                max_gust: get("gust").fold(None, max_opt).map(r1),
                // 5분 평균 일사(W/m²) × 300초
                solar_mj: r2(get("solar").sum::<f64>() * 300.0 / 1e6),
                wind_dir: wind_dir.map(f64::round),
                wind_dir_name: wind_dir.map(weather::compass16),
                coverage: r1((temps.len() as f64 / SAMPLES_PER_DAY * 100.0).min(100.0)),
            };
            (date, stats)
        })
        .collect()
}

#[derive(Debug, Serialize, PartialEq)]
pub struct MonthStats {
    pub month: String,
    pub days_with_data: usize,
    pub mean_temp: Option<f64>,
    pub max_temp: Option<(f64, String)>,
    pub min_temp: Option<(f64, String)>,
    pub precip: f64,
    pub rain_days: usize,
    pub max_gust: Option<(f64, String)>,
    pub solar_mj: f64,
    pub prevailing_wind: Option<&'static str>,
    /// 지난 날까지의 관측 비율(%)
    pub coverage: f64,
}

/// `elapsed_days`: 관측 비율의 분모가 되는 날 수(진행 중인 오늘은 지난 비율만큼)
pub fn month_stats(month: &str, days: &[DayStats], elapsed_days: f64) -> MonthStats {
    let best = |f: fn(&DayStats) -> Option<f64>, hi: bool| {
        days.iter()
            .filter_map(|d| f(d).map(|v| (v, d.date.clone())))
            .fold(None::<(f64, String)>, |acc, (v, date)| match acc {
                Some((a, _)) if (hi && a >= v) || (!hi && a <= v) => acc,
                _ => Some((v, date)),
            })
    };
    // 우세 풍향: 일별 평균 풍향의 16방위 중 가장 많이 나온 것
    let mut dirs: HashMap<&'static str, usize> = HashMap::new();
    for name in days.iter().filter_map(|d| d.wind_dir_name) {
        *dirs.entry(name).or_default() += 1;
    }
    let means: Vec<f64> = days.iter().filter_map(|d| d.mean_temp).collect();
    let covered: f64 = days.iter().map(|d| d.coverage).sum();
    MonthStats {
        month: month.to_string(),
        days_with_data: days.len(),
        mean_temp: mean(&means).map(r1),
        max_temp: best(|d| d.max_temp, true),
        min_temp: best(|d| d.min_temp, false),
        precip: r1(days.iter().map(|d| d.precip).sum()),
        rain_days: days.iter().filter(|d| d.precip >= RAIN_DAY_MM).count(),
        max_gust: best(|d| d.max_gust, true),
        solar_mj: r1(days.iter().map(|d| d.solar_mj).sum()),
        prevailing_wind: dirs.into_iter().max_by_key(|(name, n)| (*n, *name)).map(|(name, _)| name),
        coverage: if elapsed_days <= 0.0 { 0.0 } else { r1((covered / elapsed_days).min(100.0)) },
    }
}

fn day_of(date: &str) -> String {
    date.rsplit('-').next().unwrap_or(date).trim_start_matches('0').to_string()
}

/// 통계로 만드는 규칙 기반 초안. 학생이 읽기 쉬운 문장으로 쓴다.
pub fn draft(m: &MonthStats, prev: Option<&MonthStats>) -> Vec<String> {
    let mon = m.month[5..].trim_start_matches('0');
    let mut out = Vec::new();
    if m.days_with_data == 0 {
        out.push(format!("{mon}월에는 관측 자료가 없습니다."));
        return out;
    }
    if let Some(t) = m.mean_temp {
        let mut s = format!("{mon}월 우리 학교 평균 기온은 {t:.1}°C였어요.");
        if let (Some((hi, hd)), Some((lo, ld))) = (&m.max_temp, &m.min_temp) {
            s += &format!(" 가장 높은 기온은 {}일 {hi:.1}°C, 가장 낮은 기온은 {}일 {lo:.1}°C였어요.", day_of(hd), day_of(ld));
        }
        out.push(s);
    }
    if let Some(p) = prev.and_then(|p| p.mean_temp.zip(m.mean_temp)) {
        let diff = p.1 - p.0;
        if diff.abs() >= 0.1 {
            out.push(format!("지난달보다 평균 기온이 {:.1}°C {}.", diff.abs(), if diff > 0.0 { "올랐어요" } else { "내려갔어요" }));
        }
    }
    out.push(if m.rain_days == 0 {
        format!("비나 눈이 {RAIN_DAY_MM}mm 넘게 온 날은 없었어요(모두 {:.1}mm).", m.precip)
    } else {
        format!("비나 눈이 온 날은 {}일이고, 모두 {:.1}mm 내렸어요.", m.rain_days, m.precip)
    });
    match (&m.max_gust, m.prevailing_wind) {
        (Some((g, d)), Some(dir)) => out.push(format!("바람은 주로 {dir}쪽에서 불어왔고, 가장 센 순간 바람은 {}일 초속 {g:.1}m였어요.", day_of(d))),
        (Some((g, d)), None) => out.push(format!("가장 센 순간 바람은 {}일 초속 {g:.1}m였어요.", day_of(d))),
        _ => {}
    }
    out.push(format!("한 달 동안 받은 햇빛 에너지는 1m²에 {:.1}MJ이에요.", m.solar_mj));
    if m.coverage < 90.0 {
        out.push(format!("관측 자료가 {:.0}%만 있어서 실제 날씨와 조금 다를 수 있어요.", m.coverage));
    }
    out
}

/* ---------- DB 읽기와 캐시 ---------- */

#[derive(Default)]
pub struct Cache {
    months: std::sync::Mutex<HashMap<String, (Instant, Arc<Vec<DayStats>>)>>,
    /// 캐시가 끝난 순간 몰린 요청이 같은 달을 여러 번 읽지 않도록 DB 읽기를 한 번에 하나씩 한다.
    loading: tokio::sync::Mutex<()>,
}

fn month_range(y: i32, m: u32) -> (NaiveDate, NaiveDate) {
    let start = NaiveDate::from_ymd_opt(y, m, 1).unwrap();
    let next = if m == 12 { NaiveDate::from_ymd_opt(y + 1, 1, 1) } else { NaiveDate::from_ymd_opt(y, m + 1, 1) }.unwrap();
    (start, next)
}

/// 리포트를 낼 수 있는 달인지(관측 시작 달 ~ 이번 달)
pub fn month_allowed(y: i32, m: u32) -> bool {
    let today = kst_date(unix_now());
    (y, m) >= FIRST_MONTH && (y, m) <= (today.year(), today.month())
}

/// 한 달의 일별 통계(캐시)
pub async fn month_days(state: &AppState, y: i32, m: u32) -> ApiResult<Arc<Vec<DayStats>>> {
    let key = format!("{y:04}-{m:02}");
    let cached = || {
        let map = state.reports.months.lock().unwrap();
        map.get(&key).filter(|(at, _)| at.elapsed() < CACHE_TTL).map(|(_, v)| v.clone())
    };
    if let Some(v) = cached() {
        return Ok(v);
    }
    let _loading = state.reports.loading.lock().await;
    if let Some(v) = cached() {
        return Ok(v);
    }
    let db = state.db()?;
    let device = state.store.read().await.device_id.clone().or_else(|| state.default_device_id.clone());
    let Some(device) = device else { return Ok(Arc::new(Vec::new())) };
    let (start, next) = month_range(y, m);
    let values = db::load_range(db, &device, kst_midnight(start), kst_midnight(next)).await?;
    let days = Arc::new(daily(&values).into_values().collect::<Vec<_>>());
    state.reports.months.lock().unwrap().insert(key, (Instant::now(), days.clone()));
    Ok(days)
}

/// 하루 통계. 없으면 None.
pub async fn day_stats(state: &AppState, date: NaiveDate) -> ApiResult<Option<DayStats>> {
    if !month_allowed(date.year(), date.month()) {
        return Ok(None);
    }
    let days = month_days(state, date.year(), date.month()).await?;
    let key = date.to_string();
    Ok(days.iter().find(|d| d.date == key).cloned())
}

/// 관측 비율의 분모: 관측 시작일 이후 지난 날 수. 오늘은 지난 시간만큼만 센다.
fn elapsed_days(y: i32, m: u32, now: i64) -> f64 {
    let (start, next) = month_range(y, m);
    let obs = NaiveDate::from_ymd_opt(OBS_START.0, OBS_START.1, OBS_START.2).unwrap();
    let from = kst_midnight(start.max(obs));
    let to = kst_midnight(next).min(now);
    ((to - from) as f64 / DAY as f64).max(0.0)
}

async fn build(state: &AppState, y: i32, m: u32) -> ApiResult<Value> {
    let days = month_days(state, y, m).await?;
    let (_, next) = month_range(y, m);
    let now = unix_now();
    let today = kst_date(now);
    let stats = month_stats(&format!("{y:04}-{m:02}"), &days, elapsed_days(y, m, now));
    let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
    let prev = if month_allowed(py, pm) {
        let pd = month_days(state, py, pm).await?;
        Some(month_stats(&format!("{py:04}-{pm:02}"), &pd, elapsed_days(py, pm, now)))
    } else {
        None
    };
    let lines = draft(&stats, prev.as_ref());
    Ok(json!({
        "month": stats.month,
        "stats": stats,
        "days": *days,
        "draft": lines,
        "complete": next <= today,
    }))
}

/* ---------- 공개 API ---------- */

pub async fn list_published(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let rows: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT month, extract(epoch FROM published_at)::bigint FROM reports WHERE status = 'published' ORDER BY month DESC",
    )
    .fetch_all(state.db()?)
    .await?;
    let list: Vec<Value> = rows.into_iter().map(|(month, at)| json!({ "month": month, "published_at": at })).collect();
    Ok(Json(json!({ "reports": list })))
}

pub async fn get_published(State(state): State<Arc<AppState>>, Path(month): Path<String>) -> ApiResult<Json<Value>> {
    let (y, m) = parse_month(&month)?;
    let row: Option<(String, Option<i64>)> = sqlx::query_as(
        "SELECT comment, extract(epoch FROM published_at)::bigint FROM reports WHERE month = $1 AND status = 'published'",
    )
    .bind(&month)
    .fetch_optional(state.db()?)
    .await?;
    let (comment, published_at) = row.ok_or_else(ApiError::not_found)?;
    let mut body = build(&state, y, m).await?;
    body["comment"] = json!(comment);
    body["published_at"] = json!(published_at);
    Ok(Json(body))
}

/* ---------- 교사 편집 ---------- */

/// 관측 시작 달부터 이번 달까지와 각 달의 상태
pub async fn teacher_list(State(state): State<Arc<AppState>>, _t: Teacher) -> ApiResult<Json<Value>> {
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT month, status FROM reports").fetch_all(state.db()?).await?;
    let status: HashMap<String, String> = rows.into_iter().collect();
    let today = kst_date(unix_now());
    let mut months = Vec::new();
    let (mut y, mut m) = (today.year(), today.month());
    while month_allowed(y, m) {
        let key = month_key(NaiveDate::from_ymd_opt(y, m, 1).unwrap());
        months.push(json!({ "month": key, "status": status.get(&key).cloned().unwrap_or_else(|| "none".into()) }));
        (y, m) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
    }
    Ok(Json(json!({ "months": months })))
}

pub async fn teacher_get(State(state): State<Arc<AppState>>, _t: Teacher, Path(month): Path<String>) -> ApiResult<Json<Value>> {
    let (y, m) = parse_month(&month)?;
    if !month_allowed(y, m) {
        return Err(ApiError::not_found());
    }
    let row: Option<(String, String)> = sqlx::query_as("SELECT comment, status FROM reports WHERE month = $1")
        .bind(&month)
        .fetch_optional(state.db()?)
        .await?;
    let mut body = build(&state, y, m).await?;
    let (comment, status) = row.unwrap_or_else(|| (String::new(), "none".into()));
    body["comment"] = json!(comment);
    body["status"] = json!(status);
    Ok(Json(body))
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ReportStatus {
    Draft,
    Published,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportIn {
    comment: String,
    status: ReportStatus,
}

pub async fn teacher_save(
    State(state): State<Arc<AppState>>,
    Teacher(t): Teacher,
    Path(month): Path<String>,
    Json(body): Json<ReportIn>,
) -> ApiResult<Json<Value>> {
    let (y, m) = parse_month(&month)?;
    if !month_allowed(y, m) {
        return Err(ApiError::not_found());
    }
    let comment = clean_text(&body.comment, "교사 코멘트", 2000, false)?;
    let status = if body.status == ReportStatus::Published { "published" } else { "draft" };
    let db = state.db()?;
    // 학교 이름으로 공개되는 글이라 게시·게시 내리기·게시된 글 고치기는 관리자만 한다. 교사는 초안을 쓴다.
    // 이미 게시된 글인지는 쓰는 문장 안에서 확인한다(확인과 쓰기 사이에 게시되는 경우를 막는다).
    if !t.admin && status == "published" {
        return Err(ApiError::forbidden("게시는 관리자만 할 수 있습니다. 초안으로 저장하고 관리자에게 알려 주세요."));
    }
    let written = sqlx::query(
        "INSERT INTO reports (month, comment, status, published_at, updated_by, updated_at)
         VALUES ($1, $2, $3, CASE WHEN $3 = 'published' THEN now() END, $4, now())
         ON CONFLICT (month) DO UPDATE SET comment = EXCLUDED.comment, status = EXCLUDED.status,
             published_at = CASE WHEN EXCLUDED.status = 'published' THEN coalesce(reports.published_at, now()) END,
             updated_by = EXCLUDED.updated_by, updated_at = now()
         WHERE $5 OR reports.status <> 'published'",
    )
    .bind(&month)
    .bind(comment)
    .bind(status)
    .bind(t.id)
    .bind(t.admin)
    .execute(db)
    .await?
    .rows_affected();
    if written == 0 {
        return Err(ApiError::forbidden("게시된 리포트는 관리자만 고칠 수 있습니다."));
    }
    auth::audit(db, t.id, &format!("report.{status}"), &month).await;
    Ok(Json(json!({ "ok": true, "status": status })))
}

fn max_opt(acc: Option<f64>, v: f64) -> Option<f64> {
    Some(acc.map_or(v, |a| a.max(v)))
}

fn min_opt(acc: Option<f64>, v: f64) -> Option<f64> {
    Some(acc.map_or(v, |a| a.min(v)))
}

fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(m: &str, value: f64, ts: i64) -> zentra::Value {
        zentra::Value { measurement: m.into(), value: Some(value), timestamp: ts, error_code: 0, unit: None, port_num: None }
    }

    // 2026-12-08 00:00 KST
    const MIDNIGHT: i64 = 1796655600;

    #[test]
    fn daily_groups_by_kst_date_and_skips_errors() {
        let mut bad = v("Air Temperature", 50.0, MIDNIGHT + 600);
        bad.error_code = 2;
        let vals = vec![
            v("Air Temperature", 9.0, MIDNIGHT - 300), // 12-07 23:55 KST
            v("Air Temperature", 1.0, MIDNIGHT),
            v("Air Temperature", 3.0, MIDNIGHT + 300),
            bad,
            v("Precipitation", 0.4, MIDNIGHT),
            v("Precipitation", 0.3, MIDNIGHT + 300),
            v("Solar Radiation", 100.0, MIDNIGHT + 300),
            v("Wind Speed", 2.0, MIDNIGHT),
            v("Wind Direction", 350.0, MIDNIGHT),
            v("Wind Speed", 2.0, MIDNIGHT + 300),
            v("Wind Direction", 10.0, MIDNIGHT + 300),
        ];
        let d = daily(&vals);
        assert_eq!(d.len(), 2);
        let day = &d[&NaiveDate::from_ymd_opt(2026, 12, 8).unwrap()];
        assert_eq!((day.max_temp, day.min_temp, day.mean_temp), (Some(3.0), Some(1.0), Some(2.0)));
        assert_eq!(day.precip, 0.7);
        assert_eq!(day.solar_mj, 0.03);
        assert_eq!(day.wind_dir_name, Some("북"));
        assert_eq!(day.coverage, 0.7);
    }

    fn day(date: &str, mean: f64, max: f64, min: f64, precip: f64, gust: f64, dir: &'static str) -> DayStats {
        DayStats {
            date: date.into(),
            mean_temp: Some(mean),
            max_temp: Some(max),
            min_temp: Some(min),
            precip,
            max_gust: Some(gust),
            solar_mj: 5.0,
            wind_dir: None,
            wind_dir_name: Some(dir),
            coverage: 100.0,
        }
    }

    #[test]
    fn month_stats_and_draft() {
        let days = vec![
            day("2026-12-08", 2.0, 8.0, -3.0, 0.0, 6.0, "북서"),
            day("2026-12-09", 0.0, 5.0, -6.5, 4.2, 11.3, "북서"),
            day("2026-12-10", 1.0, 6.0, -2.0, 0.2, 7.0, "서"),
        ];
        let m = month_stats("2026-12", &days, 4.0);
        assert_eq!(m.mean_temp, Some(1.0));
        assert_eq!(m.max_temp, Some((8.0, "2026-12-08".into())));
        assert_eq!(m.min_temp, Some((-6.5, "2026-12-09".into())));
        assert_eq!((m.precip, m.rain_days), (4.4, 1));
        assert_eq!(m.max_gust, Some((11.3, "2026-12-09".into())));
        assert_eq!(m.prevailing_wind, Some("북서"));
        assert_eq!(m.coverage, 75.0);
        let text = draft(&m, None).join(" ");
        assert!(text.contains("12월 우리 학교 평균 기온은 1.0°C"), "{text}");
        assert!(text.contains("8일 8.0°C"), "{text}");
        assert!(text.contains("비나 눈이 온 날은 1일"), "{text}");
        assert!(text.contains("관측 자료가 75%만"), "{text}");
        let prev = month_stats("2026-11", &[day("2026-11-01", 3.5, 9.0, 0.0, 0.0, 3.0, "남")], 1.0);
        assert!(draft(&m, Some(&prev)).join(" ").contains("2.5°C 내려갔어요"));
    }

    #[test]
    fn elapsed_counts_from_observation_start() {
        // 2026-12-10 18:00 KST: 12-08 0시부터 2.75일
        let now = kst_midnight(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap()) + 18 * 3600;
        assert_eq!(elapsed_days(2026, 12, now), 2.75);
        // 끝난 달은 그 달 전체
        let later = kst_midnight(NaiveDate::from_ymd_opt(2027, 3, 5).unwrap());
        assert_eq!(elapsed_days(2027, 1, later), 31.0);
    }

    #[test]
    fn empty_month_draft() {
        let m = month_stats("2027-01", &[], 0.0);
        assert_eq!(draft(&m, None), vec!["1월에는 관측 자료가 없습니다.".to_string()]);
    }
}
