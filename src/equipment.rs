//! 기상 동아리 장비 점검 기록. 교사 계정으로 입력하고, 대시보드에는 마지막 점검일만 공개한다.

use std::sync::Arc;

use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    api::{clean_text, kst_date, parse_date, unix_now, ApiError, ApiResult},
    auth::{self, Teacher},
    AppState,
};

/// 분기마다 점검을 권한다.
const CHECK_EVERY_DAYS: i64 = 90;

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State3 {
    Ok,
    Issue,
    Fixed,
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Items {
    /// 배터리·태양광 패널
    battery: State3,
    /// 강수 센서 깔때기 막힘
    rain_gauge: State3,
    /// 수평(기포 수준기)
    level: State3,
    /// 센서 오염(새 배설물·거미줄 등)
    cleanliness: State3,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckIn {
    checked_on: String,
    items: Items,
    #[serde(default)]
    memo: String,
}

pub async fn create(State(state): State<Arc<AppState>>, Teacher(t): Teacher, Json(body): Json<CheckIn>) -> ApiResult<Json<Value>> {
    let db = state.db()?;
    let date = parse_date(&body.checked_on)?;
    let today = kst_date(unix_now());
    if date > today || (today - date).num_days() > 365 {
        return Err(ApiError::bad("점검일은 오늘부터 1년 전까지 고를 수 있습니다."));
    }
    let memo = clean_text(&body.memo, "메모", 500, false)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO equipment_checks (teacher_id, checked_on, items, memo) VALUES ($1, $2::date, $3, $4) RETURNING id",
    )
    .bind(t.id)
    .bind(date.to_string())
    .bind(sqlx::types::Json(&body.items))
    .bind(memo)
    .fetch_one(db)
    .await?;
    auth::audit(db, t.id, "equipment.create", &id.to_string()).await;
    Ok(Json(json!({ "id": id })))
}

pub async fn list(State(state): State<Arc<AppState>>, _t: Teacher) -> ApiResult<Json<Value>> {
    let rows: Vec<(i64, String, sqlx::types::Json<Value>, String, Option<String>)> = sqlx::query_as(
        "SELECT e.id, e.checked_on::text, e.items, e.memo, t.name
         FROM equipment_checks e LEFT JOIN teachers t ON t.id = e.teacher_id
         ORDER BY e.checked_on DESC, e.id DESC LIMIT 100",
    )
    .fetch_all(state.db()?)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(id, on, items, memo, who)| json!({ "id": id, "checked_on": on, "items": items.0, "memo": memo, "by": who }))
        .collect();
    Ok(Json(json!({ "checks": list })))
}

/// 공개: 마지막 점검일과 다음 점검 권장일(메모·점검자는 내보내지 않는다)
pub async fn latest(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    let Some(db) = state.db.as_ref() else { return Ok(Json(json!({ "checked_on": null }))) };
    let row: Option<(String, String, sqlx::types::Json<Value>)> = sqlx::query_as(
        "SELECT checked_on::text, (checked_on + $1::int)::text, items FROM equipment_checks ORDER BY checked_on DESC, id DESC LIMIT 1",
    )
    .bind(CHECK_EVERY_DAYS as i32)
    .fetch_optional(db)
    .await?;
    let today = kst_date(unix_now()).to_string();
    Ok(Json(match row {
        Some((on, due, items)) => {
            let issues = items.0.as_object().map_or(0, |o| o.values().filter(|v| v == &&json!("issue")).count());
            json!({ "checked_on": on, "next_due": due, "overdue": due < today, "issues": issues })
        }
        None => json!({ "checked_on": null }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_reject_unknown() {
        let ok = r#"{"battery":"ok","rain_gauge":"fixed","level":"issue","cleanliness":"ok"}"#;
        assert!(serde_json::from_str::<Items>(ok).is_ok());
        assert!(serde_json::from_str::<Items>(r#"{"battery":"ok","rain_gauge":"ok","level":"ok","cleanliness":"ok","x":1}"#).is_err());
        assert!(serde_json::from_str::<Items>(r#"{"battery":"good","rain_gauge":"ok","level":"ok","cleanliness":"ok"}"#).is_err());
    }
}
