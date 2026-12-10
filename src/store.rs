//! 수집한 측정값을 메모리에 보관하고 대시보드용 요약을 만든다.
//!
//! 최근 8일만 보관한다. 장기 보관은 DB(`db.rs`)가 맡고, 재시작하면 DB에서 다시 채운다
//! (DB가 없으면 수집기가 ZENTRA에서 7일치를 다시 받는다).

use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, FixedOffset, TimeZone};
use serde_json::{json, Value as Json};

use crate::{weather, zentra};

pub type Row = HashMap<&'static str, f64>;

pub const RETAIN_SECS: i64 = 8 * 86400;
const KST_OFFSET: i64 = 9 * 3600;
const HOUR: i64 = 3600;
const DAY: i64 = 86400;
/// 일사량 적분 시 한 측정값이 대표하는 최대 시간. 업로드 누락 구간을 메우지 않기 위함이다.
const MAX_STEP_SECS: i64 = 900;

/// ZENTRA 측정 항목 이름 → 내부 키. 여기 없는 항목(EC, Drop Counts 등)은 버린다.
pub fn key_for(measurement: &str) -> Option<&'static str> {
    Some(match measurement {
        "Air Temperature" => "air_temp",
        "Max Air Temperature" => "max_air_temp",
        "Min Air Temperature" => "min_air_temp",
        "Dew Point" => "dew_point",
        "Relative Humidity" => "rh",
        "Vapor Pressure" => "vapor_pressure",
        "VPD" => "vpd",
        "Atmospheric Pressure" => "pressure",
        "Wind Speed" => "wind_speed",
        "Wind Direction" => "wind_dir",
        "Gust Speed" => "gust",
        "Precipitation" => "precip",
        "Max Precip Rate" => "max_precip_rate",
        "Solar Radiation" => "solar",
        "Reference ET" => "ref_et",
        "Battery Percent" => "battery_pct",
        "Battery Voltage" => "battery_mv",
        "Signal" => "signal",
        "Tilt Angle" => "tilt",
        "Lightning Strike Count" => "lightning_count",
        "Lightning Average Distance" => "lightning_dist",
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub enum Range {
    Day,
    Week,
}

#[derive(Default)]
pub struct Store {
    pub device_id: Option<String>,
    rows: BTreeMap<i64, Row>,
    pub last_success: Option<i64>,
    pub last_error: Option<String>,
    /// 첫 7일치 수집이 끝났는지
    pub ready: bool,
}

impl Store {
    /// 오류 코드가 있거나 값이 없는 측정값은 결측으로 보고 버린다. 저장한 값 개수를 돌려준다.
    pub fn ingest(&mut self, values: Vec<zentra::Value>) -> usize {
        let mut n = 0;
        for v in values {
            let (Some(val), Some(key)) = (v.value, key_for(&v.measurement)) else { continue };
            if v.error_code != 0 || !val.is_finite() {
                continue;
            }
            self.rows.entry(v.timestamp).or_default().insert(key, val);
            n += 1;
        }
        if let Some(&last) = self.rows.keys().next_back() {
            self.rows = self.rows.split_off(&(last - RETAIN_SECS));
        }
        n
    }

    pub fn last_ts(&self) -> Option<i64> {
        self.rows.keys().next_back().copied()
    }

    pub fn summary(&self) -> Json {
        json!({
            "device_id": self.device_id,
            "ready": self.ready,
            "last_success": self.last_success,
            "last_error": self.last_error,
            "rows": self.rows.len(),
            "first_ts": self.rows.keys().next(),
            "last_ts": self.rows.keys().next_back(),
        })
    }

    pub fn dashboard(&self, range: Range) -> Json {
        let Some((&now, latest)) = self.rows.iter().next_back() else {
            return json!({ "collector": self.summary(), "latest_ts": null });
        };
        let kst = FixedOffset::east_opt(KST_OFFSET as i32).unwrap();
        let month = kst.timestamp_opt(now, 0).unwrap().month();
        let day_start = now - (now + KST_OFFSET).rem_euclid(DAY);

        let t = latest.get("air_temp").copied();
        let rh = latest.get("rh").copied();
        let wind = latest.get("wind_speed").copied();
        let feels = t.map(|t| weather::feels_like(t, rh, wind, month));
        let wind_dir = latest.get("wind_dir").copied();

        let last_hour = self.rows.range(now - HOUR + 1..);
        let precip_1h: f64 = last_hour.clone().filter_map(|(_, r)| r.get("precip")).sum();
        let gust_1h = last_hour.clone().filter_map(|(_, r)| r.get("gust").copied()).fold(None, max_opt);

        // 3시간 기압 변화(기압 경향). 3시간 전 ±30분 안의 값이 있을 때만 낸다.
        let pressure_3h = self
            .rows
            .range(..=now - 3 * HOUR)
            .next_back()
            .filter(|(ts, _)| now - 3 * HOUR - **ts <= 1800)
            .and_then(|(_, r)| r.get("pressure"))
            .zip(latest.get("pressure"))
            .map(|(before, now)| (now - before) * 10.0);

        let today = self.today_stats(day_start);
        let lightning = self.lightning_status(now);

        let series = match range {
            Range::Day => self.raw_series(now - DAY),
            Range::Week => self.hourly_series(now - 7 * DAY),
        };
        let precip_bars = match range {
            Range::Day => self.precip_buckets(now - now.rem_euclid(HOUR) - 23 * HOUR, HOUR, 24),
            Range::Week => self.precip_buckets(day_start - 6 * DAY, DAY, 7),
        };
        let since = match range {
            Range::Day => now - DAY,
            Range::Week => now - 7 * DAY,
        };

        json!({
            "collector": self.summary(),
            "latest_ts": now,
            "latest": {
                "air_temp": t.map(r1),
                "feels_like": feels.map(r1),
                "rh": rh.map(r1),
                "dew_point": latest.get("dew_point").copied().map(r1),
                "vapor_pressure": latest.get("vapor_pressure").copied().map(r3),
                "vpd": latest.get("vpd").copied().map(r2),
                "pressure_hpa": latest.get("pressure").map(|p| r1(p * 10.0)),
                "pressure_3h_hpa": pressure_3h.map(r1),
                "wind_speed": wind.map(r1),
                "wind_dir": wind_dir.map(|d| d.round()),
                "wind_dir_name": wind_dir.map(weather::compass16),
                "beaufort": wind.map(|w| { let (n, name) = weather::beaufort(w); json!({ "level": n, "name": name }) }),
                "gust": latest.get("gust").copied().map(r1),
                "solar": latest.get("solar").copied().map(|v| v.round()),
                "precip_1h": r1(precip_1h),
            },
            "today": today,
            "safety": [
                safety("heat", "폭염", feels, 33.0, "°C", "체감온도 33°C 이상", "야외 체육 실내 전환, 수분 섭취 안내"),
                safety("wind", "강풍", gust_1h, 14.0, "m/s", "최근 1시간 순간 돌풍 14m/s 이상", "천막·현수막 등 야외 시설 점검"),
                safety("rain", "호우", Some(precip_1h), 30.0, "mm", "최근 1시간 강수 30mm 이상", "하교 지도, 배수구 점검"),
                lightning,
            ],
            "device": {
                "battery_pct": latest.get("battery_pct").copied(),
                "battery_v": latest.get("battery_mv").map(|v| r2(v / 1000.0)),
                "signal": latest.get("signal").copied(),
                "tilt": latest.get("tilt").copied().map(r1),
            },
            "series": series,
            "precip_bars": precip_bars,
            "wind_rose": self.wind_rose(since),
        })
    }

    fn today_stats(&self, day_start: i64) -> Json {
        let mut max_t: Option<(f64, i64)> = None;
        let mut min_t: Option<(f64, i64)> = None;
        let mut max_gust: Option<(f64, i64)> = None;
        let (mut precip, mut solar_j) = (0.0, 0.0);
        // 자정을 넘는 구간은 자정부터만 센다.
        let mut prev: Option<i64> = self.rows.range(..day_start).next_back().map(|_| day_start);
        for (&ts, r) in self.rows.range(day_start..) {
            if let Some(v) = r.get("max_air_temp").or(r.get("air_temp")) {
                if max_t.is_none_or(|(m, _)| *v > m) {
                    max_t = Some((*v, ts));
                }
            }
            if let Some(v) = r.get("min_air_temp").or(r.get("air_temp")) {
                if min_t.is_none_or(|(m, _)| *v < m) {
                    min_t = Some((*v, ts));
                }
            }
            if let Some(v) = r.get("gust") {
                if max_gust.is_none_or(|(m, _)| *v > m) {
                    max_gust = Some((*v, ts));
                }
            }
            precip += r.get("precip").copied().unwrap_or(0.0);
            // 5분 평균 일사(W/m²) × 시간(s) = J/m²
            let step = prev.map_or(300, |p| (ts - p).clamp(0, MAX_STEP_SECS));
            solar_j += r.get("solar").copied().unwrap_or(0.0) * step as f64;
            prev = Some(ts);
        }
        let pair = |p: Option<(f64, i64)>| p.map(|(v, ts)| json!({ "value": r1(v), "ts": ts }));
        json!({
            "max_temp": pair(max_t),
            "min_temp": pair(min_t),
            "max_gust": pair(max_gust),
            "precip": r1(precip),
            "solar_mj": r2(solar_j / 1e6),
        })
    }

    fn lightning_status(&self, now: i64) -> Json {
        let has_sensor = self.rows.values().any(|r| r.contains_key("lightning_count"));
        let base = json!({
            "id": "lightning", "name": "낙뢰", "unit": "km", "threshold": 10.0,
            "rule": "10km 이내 낙뢰 감지", "action": "야외 활동 중단, 마지막 감지 후 30분 지나면 재개",
        });
        let mut item = base;
        if !has_sensor {
            item["status"] = json!("unknown");
            item["value"] = Json::Null;
            item["note"] = json!("이 관측기 데이터에는 낙뢰 항목이 없습니다.");
            return item;
        }
        let nearest = self
            .rows
            .range(now - 30 * 60..)
            .filter(|(_, r)| r.get("lightning_count").is_some_and(|c| *c > 0.0))
            .filter_map(|(_, r)| r.get("lightning_dist").copied())
            .fold(None, min_opt);
        item["value"] = json!(nearest.map(r1));
        item["status"] = json!(match nearest {
            Some(d) if d <= 10.0 => "critical",
            Some(_) => "warning",
            None => "good",
        });
        item
    }

    fn raw_series(&self, since: i64) -> Json {
        let rows: Vec<(i64, &Row)> = self.rows.range(since + 1..).map(|(t, r)| (*t, r)).collect();
        let col = |k: &str, f: fn(f64) -> f64| -> Vec<Option<f64>> { rows.iter().map(|(_, r)| r.get(k).map(|v| f(*v))).collect() };
        json!({
            "step": 300,
            "t": rows.iter().map(|(t, _)| t).collect::<Vec<_>>(),
            "air_temp": col("air_temp", r1),
            "dew_point": col("dew_point", r1),
            "rh": col("rh", r1),
            "pressure_hpa": col("pressure", |p| r1(p * 10.0)),
            "wind_speed": col("wind_speed", r2),
            "gust": col("gust", r2),
            "solar": col("solar", f64::round),
        })
    }

    /// 7일 보기는 1시간 단위로 묶는다(평균, 돌풍은 최댓값).
    fn hourly_series(&self, since: i64) -> Json {
        let mut buckets: BTreeMap<i64, Vec<&Row>> = BTreeMap::new();
        for (ts, r) in self.rows.range(since + 1..) {
            buckets.entry(ts - ts.rem_euclid(HOUR)).or_default().push(r);
        }
        let col = |k: &str, max: bool, f: fn(f64) -> f64| -> Vec<Option<f64>> {
            buckets
                .values()
                .map(|rs| {
                    let vals = rs.iter().filter_map(|r| r.get(k).copied());
                    if max { vals.fold(None, max_opt) } else { mean(vals) }.map(f)
                })
                .collect()
        };
        json!({
            "step": 3600,
            "t": buckets.keys().collect::<Vec<_>>(),
            "air_temp": col("air_temp", false, r1),
            "dew_point": col("dew_point", false, r1),
            "rh": col("rh", false, r1),
            "pressure_hpa": col("pressure", false, |p| r1(p * 10.0)),
            "wind_speed": col("wind_speed", false, r2),
            "gust": col("gust", true, r2),
            "solar": col("solar", false, f64::round),
        })
    }

    /// `start`부터 `step` 간격 `count`개 구간의 강수 합계. 데이터가 없는 구간은 null.
    fn precip_buckets(&self, start: i64, step: i64, count: i64) -> Json {
        let (mut t, mut mm) = (Vec::new(), Vec::new());
        for i in 0..count {
            let from = start + i * step;
            let vals: Vec<f64> = self.rows.range(from..from + step).filter_map(|(_, r)| r.get("precip").copied()).collect();
            t.push(from);
            mm.push(if vals.is_empty() { None } else { Some(r1(vals.iter().sum())) });
        }
        json!({ "step": step, "t": t, "mm": mm })
    }

    /// 16방위별 바람 빈도. 0.3m/s 미만은 '고요'로 따로 센다.
    fn wind_rose(&self, since: i64) -> Json {
        let mut counts = [0u32; 16];
        let mut calm = 0u32;
        for r in self.rows.range(since + 1..).map(|(_, r)| r) {
            let (Some(speed), Some(dir)) = (r.get("wind_speed"), r.get("wind_dir")) else { continue };
            if *speed < 0.3 {
                calm += 1;
            } else {
                counts[((dir.rem_euclid(360.0) + 11.25) / 22.5) as usize % 16] += 1;
            }
        }
        json!({ "counts": counts, "calm": calm, "total": counts.iter().sum::<u32>() + calm })
    }
}

fn safety(id: &str, name: &str, value: Option<f64>, threshold: f64, unit: &str, rule: &str, action: &str) -> Json {
    // 기준의 80%부터 '주의'로 미리 알린다.
    let status = match value {
        None => "unknown",
        Some(v) if v >= threshold => "critical",
        Some(v) if v >= threshold * 0.8 => "warning",
        Some(_) => "good",
    };
    json!({
        "id": id, "name": name, "status": status, "value": value.map(r1), "unit": unit,
        "threshold": threshold, "rule": rule, "action": action,
    })
}

fn max_opt(acc: Option<f64>, v: f64) -> Option<f64> {
    Some(acc.map_or(v, |a| a.max(v)))
}

fn min_opt(acc: Option<f64>, v: f64) -> Option<f64> {
    Some(acc.map_or(v, |a| a.min(v)))
}

fn mean(vals: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = vals.fold((0.0, 0), |(s, n), v| (s + v, n + 1));
    (n > 0).then(|| sum / n as f64)
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn r3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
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
    fn ingest_skips_errors_and_unknown() {
        let mut s = Store::default();
        let mut bad = v("Air Temperature", 99.0, MIDNIGHT);
        bad.error_code = 3;
        let n = s.ingest(vec![bad, v("EC", 0.0, MIDNIGHT), v("Air Temperature", 5.0, MIDNIGHT + 300)]);
        assert_eq!(n, 1);
        assert_eq!(s.rows.len(), 1);
    }

    #[test]
    fn today_sums_precip_and_solar() {
        let mut s = Store::default();
        // 전날 값은 오늘 합계에 들어가지 않는다.
        s.ingest(vec![v("Precipitation", 5.0, MIDNIGHT - 300)]);
        for i in 0..12 {
            let ts = MIDNIGHT + 300 * (i + 1);
            s.ingest(vec![v("Precipitation", 0.5, ts), v("Solar Radiation", 100.0, ts), v("Air Temperature", i as f64, ts)]);
        }
        let d = s.dashboard(Range::Day);
        assert_eq!(d["today"]["precip"], json!(6.0));
        // 100 W/m² × 3600 s = 0.36 MJ/m²
        assert_eq!(d["today"]["solar_mj"], json!(0.36));
        assert_eq!(d["today"]["max_temp"]["value"], json!(11.0));
        assert_eq!(d["latest"]["precip_1h"], json!(6.0));
    }

    #[test]
    fn safety_levels() {
        assert_eq!(safety("x", "x", Some(33.0), 33.0, "", "", "")["status"], "critical");
        assert_eq!(safety("x", "x", Some(27.0), 33.0, "", "", "")["status"], "warning");
        assert_eq!(safety("x", "x", Some(10.0), 33.0, "", "", "")["status"], "good");
        assert_eq!(safety("x", "x", None, 33.0, "", "", "")["status"], "unknown");
    }

    #[test]
    fn lightning_unknown_without_sensor() {
        let mut s = Store::default();
        s.ingest(vec![v("Air Temperature", 5.0, MIDNIGHT)]);
        assert_eq!(s.dashboard(Range::Day)["safety"][3]["status"], "unknown");
    }

    #[test]
    fn pressure_tendency_in_hpa() {
        let mut s = Store::default();
        s.ingest(vec![v("Atmospheric Pressure", 100.80, MIDNIGHT), v("Atmospheric Pressure", 100.65, MIDNIGHT + 3 * HOUR)]);
        assert_eq!(s.dashboard(Range::Day)["latest"]["pressure_3h_hpa"], json!(-1.5));
    }

    #[test]
    fn retains_eight_days() {
        let mut s = Store::default();
        s.ingest(vec![v("Air Temperature", 1.0, MIDNIGHT - 10 * DAY), v("Air Temperature", 2.0, MIDNIGHT)]);
        assert_eq!(s.rows.len(), 1);
    }
}
