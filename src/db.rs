//! PostgreSQL 장기 보관소. `DATABASE_URL`이 있을 때만 쓴다.
//!
//! ZENTRA 원자료를 오류 값까지 그대로 쌓는다(`measurements` 테이블, 스키마는 `migrations/`).
//! 같은 측정값을 다시 받으면 덮어쓴다. 서버가 다시 시작하면 최근 값을 여기서 읽어 Store를 채운다.

use std::collections::BTreeMap;

use sqlx::{postgres::PgPoolOptions, PgPool};

use crate::zentra::Value;

/// 접속은 처음 쿼리할 때 한다. DB가 늦게 떠도 서버(헬스체크)는 먼저 뜬다.
pub fn connect_lazy(url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new().max_connections(5).connect_lazy(url)
}

pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations").run(pool).await
}

/// 저장된 마지막 측정 시각(unix 초)
pub async fn last_timestamp(pool: &PgPool, device_id: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT extract(epoch FROM max(measured_at))::bigint FROM measurements WHERE device_id = $1")
        .bind(device_id)
        .fetch_one(pool)
        .await
}

/// `since` 이후(초과) 측정값
pub async fn load_since(pool: &PgPool, device_id: &str, since: i64) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<(String, Option<f64>, i64, i32)> = sqlx::query_as(
        "SELECT measurement, value, extract(epoch FROM measured_at)::bigint, error_code
         FROM measurements WHERE device_id = $1 AND measured_at > to_timestamp($2)",
    )
    .bind(device_id)
    .bind(since)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(measurement, value, timestamp, error_code)| Value {
            measurement,
            value,
            timestamp,
            error_code: error_code.into(),
            unit: None,
            port_num: None,
        })
        .collect())
}

/// `[from, to)` 구간의 정상 측정값(`error_code=0`). 리포트·일지 통계용
pub async fn load_range(pool: &PgPool, device_id: &str, from: i64, to: i64) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<(String, Option<f64>, i64)> = sqlx::query_as(
        "SELECT measurement, value, extract(epoch FROM measured_at)::bigint
         FROM measurements
         WHERE device_id = $1 AND measured_at >= to_timestamp($2) AND measured_at < to_timestamp($3) AND error_code = 0",
    )
    .bind(device_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(measurement, value, timestamp)| Value { measurement, value, timestamp, error_code: 0, unit: None, port_num: None })
        .collect())
}

/// 한 페이지를 한 문장으로 넣는다. 페이지 안의 중복 키는 마지막 값만 남긴다
/// (ON CONFLICT DO UPDATE는 같은 행을 두 번 고칠 수 없다).
pub async fn save(pool: &PgPool, device_id: &str, values: &[Value]) -> Result<(), sqlx::Error> {
    let mut rows: BTreeMap<(i64, &str, i32), &Value> = BTreeMap::new();
    for v in values {
        rows.insert((v.timestamp, &v.measurement, v.port_num.unwrap_or(0)), v);
    }
    if rows.is_empty() {
        return Ok(());
    }
    let (mut ts, mut names, mut ports, mut vals, mut units, mut codes) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for ((t, name, port), v) in rows {
        ts.push(t);
        names.push(name);
        ports.push(port);
        vals.push(v.value.filter(|x| x.is_finite()));
        units.push(v.unit.as_deref());
        codes.push(i32::try_from(v.error_code).unwrap_or(i32::MAX));
    }
    sqlx::query(
        "INSERT INTO measurements (device_id, measured_at, measurement, port_num, value, unit, error_code)
         SELECT $1, to_timestamp(t), m, p, v, u, e
         FROM unnest($2::bigint[], $3::text[], $4::int[], $5::float8[], $6::text[], $7::int[]) AS x(t, m, p, v, u, e)
         ON CONFLICT (device_id, measured_at, measurement, port_num)
         DO UPDATE SET value = EXCLUDED.value, unit = EXCLUDED.unit, error_code = EXCLUDED.error_code",
    )
    .bind(device_id)
    .bind(ts)
    .bind(names)
    .bind(ports)
    .bind(vals)
    .bind(units)
    .bind(codes)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(m: &str, value: Option<f64>, ts: i64, error_code: i64) -> Value {
        Value { measurement: m.into(), value, timestamp: ts, error_code, unit: Some("°C".into()), port_num: Some(1) }
    }

    // 실제 PostgreSQL이 있어야 한다: DATABASE_URL=... cargo test -- --include-ignored
    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "DATABASE_URL 필요"]
    async fn save_upserts_and_loads(pool: PgPool) {
        let dev = "TEST-1";
        // 같은 페이지 안의 중복 키는 마지막 값만 남는다.
        save(&pool, dev, &[v("Air Temperature", Some(1.0), 1000, 0), v("Air Temperature", Some(2.0), 1000, 0)]).await.unwrap();
        // 다시 받으면 덮어쓴다. 오류 값과 NaN도 원자료로 남긴다(NaN은 NULL로).
        save(&pool, dev, &[v("Air Temperature", Some(3.0), 1000, 0), v("Dew Point", Some(f64::NAN), 1300, 16)]).await.unwrap();
        save(&pool, "OTHER", &[v("Air Temperature", Some(9.0), 5000, 0)]).await.unwrap();

        assert_eq!(last_timestamp(&pool, dev).await.unwrap(), Some(1300));
        assert_eq!(last_timestamp(&pool, "NONE").await.unwrap(), None);

        let mut rows = load_since(&pool, dev, 0).await.unwrap();
        rows.sort_by_key(|r| r.timestamp);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].value, rows[0].error_code), (Some(3.0), 0));
        assert_eq!((rows[1].value, rows[1].error_code), (None, 16));
        assert!(load_since(&pool, dev, 1300).await.unwrap().is_empty());
    }
}
