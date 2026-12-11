//! 학생 하늘 사진(구름·밤하늘·노을 등)과 촬영 설정.
//!
//! 화면이 사진을 긴 변 1600px JPEG로 줄여 base64로 보내고, 사진의 EXIF에서 고른 촬영 설정만 따로 보낸다.
//! 서버는 화면을 믿지 않고 JPEG를 다시 훑어 메타데이터 구간(APP0~APP15·COM)과 EOI 뒤 자료를 지운 바이트만 저장한다.
//! 촬영 설정은 `deny_unknown_fields`로 허용한 항목만 받는다(GPS·기종·일련번호·소유자 등은 받을 자리가 없다).
//! 학생은 자기 모둠 사진만, 교사는 자기 수업(관리자는 전체) 사진만 본다.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    api::{clean_text, kst, unix_now, ApiError, ApiResult},
    auth::{self, Student, Teacher},
    classes::owned_class,
    AppState,
};

/// 저장하는 JPEG 한 장의 최대 크기(메타데이터를 지운 뒤)
pub const MAX_IMAGE_BYTES: usize = 1_500_000;
/// 업로드 요청 본문 한도: base64(4/3배)와 JSON 여유
pub const UPLOAD_BODY_LIMIT: usize = 2_200_000;
/// 화면은 1600px로 줄여 보낸다. 서버는 조금 넉넉히 받는다.
const MAX_SIDE: u16 = 2048;
const MAX_PHOTOS_PER_CLASS: i64 = 300;

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum PhotoKind {
    Cloud,
    NightSky,
    Sky,
    Other,
}

impl PhotoKind {
    fn as_str(self) -> &'static str {
        match self {
            PhotoKind::Cloud => "cloud",
            PhotoKind::NightSky => "night_sky",
            PhotoKind::Sky => "sky",
            PhotoKind::Other => "other",
        }
    }
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum WhiteBalance {
    Auto,
    Manual,
}

/// 다음 촬영에 참고할 설정값. 모두 비어 있을 수 있다(메신저로 받은 사진 등은 EXIF가 없다).
#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// 카메라 시계의 촬영 시각 `YYYY-MM-DDTHH:MM`(시간대 정보 없음)
    pub taken_at: Option<String>,
    /// 셔터 속도(초). 1/250초면 0.004
    pub exposure_time: Option<f64>,
    /// 조리개 f값
    pub f_number: Option<f64>,
    pub iso: Option<u32>,
    /// 실제 초점거리(mm)
    pub focal_length: Option<f64>,
    /// 35mm 환산 초점거리(mm)
    pub focal_length_35mm: Option<u32>,
    /// 노출 보정(EV)
    pub exposure_bias: Option<f64>,
    /// 플래시가 터졌는지
    pub flash: Option<bool>,
    pub white_balance: Option<WhiteBalance>,
}

fn in_range(v: Option<f64>, lo: f64, hi: f64, field: &str) -> ApiResult<Option<f64>> {
    match v {
        Some(x) if !x.is_finite() || x < lo || x > hi => Err(ApiError::bad(format!("{field} 값이 너무 크거나 작아요({lo}~{hi})."))),
        _ => Ok(v),
    }
}

fn round(v: Option<f64>, digits: i32) -> Option<f64> {
    let k = 10f64.powi(digits);
    v.map(|x| (x * k).round() / k)
}

impl Settings {
    fn validate(mut self, now: i64) -> ApiResult<Self> {
        self.exposure_time = in_range(self.exposure_time, 1e-5, 3600.0, "셔터 속도")?;
        self.f_number = round(in_range(self.f_number, 0.5, 64.0, "조리개(f값)")?, 1);
        self.focal_length = round(in_range(self.focal_length, 0.5, 2000.0, "초점거리")?, 1);
        self.exposure_bias = round(in_range(self.exposure_bias, -10.0, 10.0, "노출 보정")?, 2);
        if self.iso.is_some_and(|v| !(1..=1_000_000).contains(&v)) {
            return Err(ApiError::bad("ISO 값이 너무 크거나 작아요(1~1000000)."));
        }
        if self.focal_length_35mm.is_some_and(|v| !(1..=5000).contains(&v)) {
            return Err(ApiError::bad("35mm 환산 초점거리 값이 너무 크거나 작아요(1~5000)."));
        }
        if let Some(t) = self.taken_at.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            let bad = || ApiError::bad("촬영 시각 형식이 올바르지 않아요.");
            let dt = NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M").map_err(|_| bad())?;
            // 카메라 시계가 조금 틀릴 수 있어 하루는 봐준다.
            let latest = chrono::DateTime::from_timestamp(now + 86400, 0).ok_or_else(bad)?.with_timezone(&kst()).naive_local();
            if dt.and_utc().timestamp() < 946_684_800 || dt > latest {
                return Err(ApiError::bad("촬영 시각이 미래이거나 너무 오래됐어요. 고쳐 주세요."));
            }
            self.taken_at = Some(dt.format("%Y-%m-%dT%H:%M").to_string());
        } else {
            self.taken_at = None;
        }
        Ok(self)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadIn {
    kind: PhotoKind,
    #[serde(default)]
    caption: String,
    #[serde(default)]
    settings: Settings,
    /// JPEG 바이트의 base64(표준 알파벳, `=` 채움). data: 접두사 없이.
    image: String,
}

/* ---------- base64·JPEG ---------- */

pub fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let s = s.as_bytes();
    if s.len() % 4 != 0 {
        return None;
    }
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let chunks = s.len() / 4;
    let mut out = Vec::with_capacity(chunks * 3);
    for (i, chunk) in s.chunks(4).enumerate() {
        let pad = if i + 1 == chunks { chunk.iter().rev().take_while(|&&c| c == b'=').count() } else { 0 };
        if pad > 2 {
            return None;
        }
        let mut n = 0u32;
        for (j, &c) in chunk.iter().enumerate() {
            n = (n << 6) | if j >= 4 - pad { 0 } else { val(c)? };
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[derive(Debug, PartialEq)]
pub struct Jpeg {
    pub bytes: Vec<u8>,
    pub width: u16,
    pub height: u16,
}

/// JPEG 구간을 처음부터 끝까지 훑어 그림에 필요한 구간만 남긴다.
/// - 지우는 것: APP0~APP15(EXIF·GPS·XMP·ICC·제조사 정보·썸네일), COM(주석), EOI 뒤에 덧붙은 자료
/// - 남기는 것: DQT·DHT·DRI·SOF0/1/2·SOS와 그 부호화 자료
/// - 거절: 그 밖의 구간(산술 부호화·무손실 등 브라우저가 못 여는 형식 포함), 잘린 파일, 너무 큰 그림
pub fn strip_jpeg(src: &[u8]) -> Option<Jpeg> {
    if src.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut out = Vec::with_capacity(src.len());
    out.extend_from_slice(&[0xFF, 0xD8]);
    let mut i = 2;
    let mut size: Option<(u16, u16)> = None;
    let mut scanned = false;
    loop {
        if *src.get(i)? != 0xFF {
            return None;
        }
        // 마커 앞의 채움 바이트(0xFF)는 몇 개든 올 수 있다.
        while *src.get(i)? == 0xFF {
            i += 1;
        }
        let m = src[i];
        i += 1;
        if m == 0xD9 {
            if !scanned {
                return None;
            }
            out.extend_from_slice(&[0xFF, 0xD9]);
            break;
        }
        let len = u16::from_be_bytes([*src.get(i)?, *src.get(i + 1)?]) as usize;
        if len < 2 {
            return None;
        }
        let seg = src.get(i..i + len)?; // 길이 2바이트 포함
        i += len;
        match m {
            0xE0..=0xEF | 0xFE => continue,
            0xC0..=0xC2 => {
                if size.is_some() || seg.len() < 8 {
                    return None;
                }
                let h = u16::from_be_bytes([seg[3], seg[4]]);
                let w = u16::from_be_bytes([seg[5], seg[6]]);
                size = Some((w, h));
            }
            0xC4 | 0xDB | 0xDD | 0xDA => {}
            _ => return None,
        }
        out.extend_from_slice(&[0xFF, m]);
        out.extend_from_slice(seg);
        if m == 0xDA {
            if size.is_none() {
                return None;
            }
            scanned = true;
            // 부호화 자료는 다음 마커까지 그대로 옮긴다. FF 00(바이트 채움)과 FF D0~D7(RSTn)은 자료의 일부다.
            let start = i;
            loop {
                if *src.get(i)? == 0xFF {
                    let next = *src.get(i + 1)?;
                    if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            out.extend_from_slice(&src[start..i]);
        }
    }
    let (w, h) = size?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    Some(Jpeg { bytes: out, width: w, height: h })
}

/* ---------- 목록 ---------- */

type Row = (i64, i16, Option<i16>, String, String, sqlx::types::Json<Settings>, i32, i32, i64);

const LIST_SQL: &str = "SELECT id, group_no, student_no, kind, caption, settings, width, height, extract(epoch FROM created_at)::bigint
     FROM photos WHERE class_id = $1 AND ($2::smallint IS NULL OR group_no = $2) ORDER BY created_at DESC LIMIT $3";

fn row_json((id, group_no, student_no, kind, caption, settings, width, height, created_at): Row) -> Value {
    json!({
        "id": id, "group_no": group_no, "student_no": student_no, "kind": kind, "caption": caption,
        "settings": settings.0, "width": width, "height": height, "created_at": created_at,
    })
}

async fn list(state: &AppState, class_id: i64, group: Option<i16>, limit: i64) -> ApiResult<Vec<Value>> {
    let rows: Vec<Row> = sqlx::query_as(LIST_SQL).bind(class_id).bind(group).bind(limit).fetch_all(state.db()?).await?;
    Ok(rows.into_iter().map(row_json).collect())
}

fn jpeg_response(bytes: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CONTENT_DISPOSITION, "inline"),
            (header::HeaderName::from_static("cross-origin-resource-policy"), "same-origin"),
        ],
        bytes,
    )
        .into_response()
}

/* ---------- 학생 ---------- */

pub async fn upload(State(state): State<Arc<AppState>>, s: Student, Json(body): Json<UploadIn>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    let key = format!("photo:{}:{}", s.class_id, s.group_no);
    if let Some(secs) = state.limiter.blocked(&key) {
        return Err(ApiError::too_many(secs));
    }
    let caption = clean_text(&body.caption, "사진 설명", 200, false)?;
    let settings = body.settings.validate(unix_now())?;
    if body.image.len() > UPLOAD_BODY_LIMIT {
        return Err(ApiError::bad("사진이 너무 커요."));
    }
    let raw = decode_base64(&body.image).ok_or_else(|| ApiError::bad("사진 자료가 올바르지 않아요."))?;
    let jpeg = strip_jpeg(&raw).ok_or_else(|| ApiError::bad("JPEG 사진만 올릴 수 있어요. 사진을 다시 골라 주세요."))?;
    if jpeg.bytes.len() > MAX_IMAGE_BYTES {
        return Err(ApiError::bad("사진이 너무 커요(1.5MB까지)."));
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM photos WHERE class_id = $1").bind(s.class_id).fetch_one(db).await?;
    if count >= MAX_PHOTOS_PER_CLASS {
        return Err(ApiError::bad("이 수업의 사진 수가 가득 찼어요. 선생님께 알려 주세요."));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO photos (class_id, group_no, student_no, kind, caption, settings, width, height, image)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(s.class_id)
    .bind(s.group_no)
    .bind(s.student_no)
    .bind(body.kind.as_str())
    .bind(&caption)
    .bind(sqlx::types::Json(&settings))
    .bind(i32::from(jpeg.width))
    .bind(i32::from(jpeg.height))
    .bind(&jpeg.bytes)
    .fetch_one(db)
    .await?;
    state.limiter.record(&key, auth::PHOTO);
    Ok(Json(json!({ "id": id })))
}

/// 우리 모둠 사진(이미지 바이트 없이 정보만)
pub async fn my_photos(State(state): State<Arc<AppState>>, s: Student) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "photos": list(&state, s.class_id, Some(s.group_no), 60).await? })))
}

/// 우리 모둠 사진의 이미지. 다른 모둠·수업 사진은 없는 것과 같은 404.
pub async fn my_image(State(state): State<Arc<AppState>>, s: Student, Path(id): Path<i64>) -> ApiResult<Response> {
    let img: Option<Vec<u8>> = sqlx::query_scalar("SELECT image FROM photos WHERE id = $1 AND class_id = $2 AND group_no = $3")
        .bind(id)
        .bind(s.class_id)
        .bind(s.group_no)
        .fetch_optional(state.db()?)
        .await?;
    Ok(jpeg_response(img.ok_or_else(ApiError::not_found)?))
}

/* ---------- 교사 ---------- */

pub async fn class_photos(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    owned_class(&state, &t, id).await?;
    Ok(Json(json!({ "photos": list(&state, id, None, MAX_PHOTOS_PER_CLASS).await? })))
}

pub async fn teacher_image(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Path(id): Path<i64>) -> ApiResult<Response> {
    let img: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT p.image FROM photos p JOIN classes c ON c.id = p.class_id WHERE p.id = $1 AND ($2 OR c.teacher_id = $3)",
    )
    .bind(id)
    .bind(t.admin)
    .bind(t.id)
    .fetch_optional(state.db()?)
    .await?;
    Ok(jpeg_response(img.ok_or_else(ApiError::not_found)?))
}

pub async fn delete_photo(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    let n = sqlx::query("DELETE FROM photos p USING classes c WHERE p.id = $1 AND c.id = p.class_id AND ($2 OR c.teacher_id = $3)")
        .bind(id)
        .bind(t.admin)
        .bind(t.id)
        .execute(db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(ApiError::not_found());
    }
    auth::audit(db, t.id, "photo.delete", &id.to_string()).await;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 그림 구간은 흉내만 낸 JPEG: EXIF(GPS 문자열 포함)·COM·EOI 뒤 덧붙은 자료가 있다.
    pub fn sample_jpeg(w: u16, h: u16) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8];
        let seg = |v: &mut Vec<u8>, m: u8, body: &[u8]| {
            v.extend_from_slice(&[0xFF, m]);
            v.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
            v.extend_from_slice(body);
        };
        seg(&mut v, 0xE1, b"Exif\0\0GPS 37.888N 127.053E Galaxy SN12345");
        seg(&mut v, 0xDB, &[0u8; 65]);
        let mut sof = vec![8];
        sof.extend_from_slice(&h.to_be_bytes());
        sof.extend_from_slice(&w.to_be_bytes());
        sof.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        seg(&mut v, 0xC0, &sof);
        seg(&mut v, 0xFE, b"comment: owner Kim");
        seg(&mut v, 0xC4, &[0u8; 20]);
        seg(&mut v, 0xDA, &[3, 1, 0, 2, 0x11, 3, 0x11, 0, 0x3F, 0]);
        v.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56]);
        v.extend_from_slice(&[0xFF, 0xD9]);
        v.extend_from_slice(b"SEFT trailer with location");
        v
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn strips_metadata_and_trailer() {
        let src = sample_jpeg(1600, 1200);
        let j = strip_jpeg(&src).unwrap();
        assert_eq!((j.width, j.height), (1600, 1200));
        for bad in [&b"Exif"[..], b"GPS", b"Galaxy", b"owner", b"SEFT"] {
            assert!(!contains(&j.bytes, bad), "{}", String::from_utf8_lossy(bad));
        }
        assert!(j.bytes.starts_with(&[0xFF, 0xD8, 0xFF, 0xDB]));
        assert!(j.bytes.ends_with(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0, 0x56, 0xFF, 0xD9]));
        // 한 번 더 지워도 같다.
        assert_eq!(strip_jpeg(&j.bytes).unwrap(), j);
    }

    #[test]
    fn rejects_non_jpeg_and_odd_jpegs() {
        assert!(strip_jpeg(b"\x89PNG\r\n\x1a\n....").is_none());
        assert!(strip_jpeg(&[0xFF, 0xD8]).is_none());
        let src = sample_jpeg(1600, 1200);
        assert!(strip_jpeg(&src[..src.len() - 40]).is_none(), "잘린 파일");
        assert!(strip_jpeg(&sample_jpeg(4000, 3000)).is_none(), "너무 큰 그림");
        assert!(strip_jpeg(&sample_jpeg(0, 10)).is_none());
        // 산술 부호화(SOF9)는 거절
        let mut arith = sample_jpeg(100, 100);
        let p = arith.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        arith[p + 1] = 0xC9;
        assert!(strip_jpeg(&arith).is_none());
    }

    #[test]
    fn base64_roundtrip() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("TWFu").unwrap(), b"Man");
        assert_eq!(decode_base64("TWE=").unwrap(), b"Ma");
        assert_eq!(decode_base64("TQ==").unwrap(), b"M");
        assert_eq!(decode_base64("/+8A").unwrap(), [0xFF, 0xEF, 0x00]);
        assert!(decode_base64("TQ=").is_none());
        assert!(decode_base64("T===").is_none());
        assert!(decode_base64("TQ==TWFu").is_none());
        assert!(decode_base64("TW-u").is_none());
    }

    #[test]
    fn settings_validation() {
        let now = 1_796_871_600; // 2026-12-10 KST
        let ok: Settings = serde_json::from_str(
            r#"{"taken_at":"2026-12-09T21:30","exposure_time":0.004,"f_number":1.84,"iso":50,"focal_length":6.66,
                "focal_length_35mm":26,"exposure_bias":-0.67,"flash":false,"white_balance":"auto"}"#,
        )
        .unwrap();
        let v = ok.validate(now).unwrap();
        assert_eq!((v.f_number, v.focal_length, v.exposure_bias), (Some(1.8), Some(6.7), Some(-0.67)));
        assert_eq!(v.taken_at.as_deref(), Some("2026-12-09T21:30"));
        assert_eq!(Settings::default().validate(now).unwrap(), Settings::default());
        // 허용하지 않은 메타데이터는 받지 않는다.
        for extra in [r#"{"gps_latitude":37.8}"#, r#"{"model":"SM-S911N"}"#, r#"{"serial":"x"}"#] {
            assert!(serde_json::from_str::<Settings>(extra).is_err(), "{extra}");
        }
        let bad = |json: &str| serde_json::from_str::<Settings>(json).unwrap().validate(now).is_err();
        assert!(bad(r#"{"exposure_time":-1}"#));
        assert!(bad(r#"{"iso":0}"#));
        assert!(bad(r#"{"f_number":100}"#));
        assert!(bad(r#"{"taken_at":"2026-12-20T10:00"}"#));
        assert!(bad(r#"{"taken_at":"어제"}"#));
        let blank: Settings = serde_json::from_str(r#"{"taken_at":"  "}"#).unwrap();
        assert_eq!(blank.validate(now).unwrap().taken_at, None);
    }
}
