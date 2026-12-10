//! API 공용: 오류 응답, 시각·날짜 도우미, 입력 문자열 정리.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use chrono::{Datelike, FixedOffset, NaiveDate, TimeZone};
use serde_json::json;

pub const KST_OFFSET: i64 = 9 * 3600;
pub const DAY: i64 = 86400;

/// `{"error": "..."}` 응답. `code`는 화면이 분기할 때 쓴다(예: `must_change_pw`).
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub msg: String,
    pub code: Option<&'static str>,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        Self { status, msg: msg.into(), code: None }
    }
    pub fn bad(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, msg)
    }
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "로그인이 필요합니다.")
    }
    pub fn forbidden(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, msg)
    }
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "찾을 수 없습니다.")
    }
    pub fn too_many(secs: u64) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, format!("시도가 너무 많습니다. {secs}초 뒤에 다시 해 주세요."))
    }
    pub fn no_db() -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "데이터베이스가 연결되어 있지 않습니다.")
    }
    pub fn with_code(mut self, code: &'static str) -> Self {
        self.code = Some(code);
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.msg, "code": self.code }))).into_response()
    }
}

/// DB 오류 내용은 로그에만 남기고 응답에는 넣지 않는다.
impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("DB 오류: {e}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "서버 오류가 났습니다. 잠시 뒤 다시 해 주세요.")
    }
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn kst() -> FixedOffset {
    FixedOffset::east_opt(KST_OFFSET as i32).unwrap()
}

pub fn kst_date(ts: i64) -> NaiveDate {
    kst().timestamp_opt(ts, 0).unwrap().date_naive()
}

/// `2026-12-10 14:05` 형식(KST)
pub fn kst_datetime(ts: i64) -> String {
    kst().timestamp_opt(ts, 0).unwrap().format("%Y-%m-%d %H:%M").to_string()
}

/// KST 날짜의 0시(unix 초)
pub fn kst_midnight(d: NaiveDate) -> i64 {
    d.and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp() - KST_OFFSET
}

pub fn parse_date(s: &str) -> ApiResult<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| ApiError::bad("날짜 형식은 YYYY-MM-DD입니다."))
}

/// `YYYY-MM` → (연, 월)
pub fn parse_month(s: &str) -> ApiResult<(i32, u32)> {
    let bad = || ApiError::bad("달 형식은 YYYY-MM입니다.");
    let (y, m) = s.split_once('-').ok_or_else(bad)?;
    if y.len() != 4 || m.len() != 2 {
        return Err(bad());
    }
    let (y, m): (i32, u32) = (y.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    NaiveDate::from_ymd_opt(y, m, 1).ok_or_else(bad)?;
    Ok((y, m))
}

pub fn month_key(d: NaiveDate) -> String {
    format!("{:04}-{:02}", d.year(), d.month())
}

/// 학년도가 끝나는 시각: 3월 1일 0시(KST). 1~2월이면 올해, 3월부터는 다음 해.
pub fn school_year_end(now: i64) -> i64 {
    let d = kst_date(now);
    let year = if d.month() >= 3 { d.year() + 1 } else { d.year() };
    kst_midnight(NaiveDate::from_ymd_opt(year, 3, 1).unwrap())
}

/// 보이지 않는 서식 문자(폭 없는 공백, BOM, 방향 제어). CSV 수식 검사를 피하거나 글을 뒤집어 보이게 하는 데 쓰일 수 있다.
pub fn is_format_char(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{00AD}')
}

/// 제어문자(줄바꿈 제외)와 보이지 않는 서식 문자를 없애고 앞뒤 공백을 지운 뒤 글자 수를 확인한다.
pub fn clean_text(s: &str, field: &str, max_chars: usize, required: bool) -> ApiResult<String> {
    let s: String = s.chars().filter(|c| *c == '\n' || !(c.is_control() || is_format_char(*c))).collect();
    let s = s.trim().to_string();
    if required && s.is_empty() {
        return Err(ApiError::bad(format!("{field}을(를) 입력해 주세요.")));
    }
    if s.chars().count() > max_chars {
        return Err(ApiError::bad(format!("{field}은(는) {max_chars}자까지 쓸 수 있습니다.")));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn school_year_ends_on_march_first() {
        // 2026-12-10 → 2027-03-01 0시 KST
        assert_eq!(school_year_end(1796871600), kst_midnight(NaiveDate::from_ymd_opt(2027, 3, 1).unwrap()));
        // 2027-02-10 → 같은 해 3월 1일
        let feb = kst_midnight(NaiveDate::from_ymd_opt(2027, 2, 10).unwrap());
        assert_eq!(school_year_end(feb), kst_midnight(NaiveDate::from_ymd_opt(2027, 3, 1).unwrap()));
    }

    #[test]
    fn months_and_text() {
        assert_eq!(parse_month("2026-12").unwrap(), (2026, 12));
        assert!(parse_month("2026-13").is_err());
        assert!(parse_month("26-1").is_err());
        assert_eq!(clean_text("  a\u{0}b\nc ", "x", 10, true).unwrap(), "ab\nc");
        assert_eq!(clean_text("\u{FEFF} \u{200B}=1+1", "x", 10, true).unwrap(), "=1+1");
        assert!(clean_text("   ", "x", 10, true).is_err());
        assert!(clean_text("가나다", "x", 2, false).is_err());
    }
}
