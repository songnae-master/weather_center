//! ZENTRA Cloud v5 API 클라이언트.
//!
//! 요청 제한: 엔드포인트별 약 5회 연속 후 분당 1회씩 회복되며, `/data`는 기기 단위로 센다.
//! 429 응답의 `detail`에 다음 허용 시각(unix 초)이 들어 있다.

use std::time::Duration;

use serde::Deserialize;

pub const BASE: &str = "https://api.zentracloud.io/v5";

#[derive(Clone)]
pub struct Client {
    pub http: reqwest::Client,
    pub token: String,
}

#[derive(Deserialize)]
pub struct DataPage {
    #[serde(default)]
    pub values: Vec<Value>,
    pub pagination: Option<Pagination>,
}

#[derive(Deserialize)]
pub struct Pagination {
    pub next_token: Option<String>,
}

#[derive(Deserialize)]
pub struct Value {
    pub measurement: String,
    pub value: Option<f64>,
    pub timestamp: i64,
    #[serde(default)]
    pub error_code: i64,
    pub unit: Option<String>,
    pub port_num: Option<i32>,
}

#[derive(Deserialize)]
struct DeviceList {
    #[serde(default)]
    devices: Vec<Device>,
}

#[derive(Deserialize)]
struct Device {
    device_id: String,
}

#[derive(Debug)]
pub enum FetchError {
    /// 다음 허용 시각(unix 초)을 알 수 있으면 담는다.
    RateLimited(Option<i64>),
    Http(u16, String),
    Other(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::RateLimited(Some(t)) => write!(f, "요청 제한(429), {t} 이후 허용"),
            FetchError::RateLimited(None) => write!(f, "요청 제한(429)"),
            FetchError::Http(code, body) => write!(f, "HTTP {code}: {}", body.chars().take(200).collect::<String>()),
            FetchError::Other(msg) => f.write_str(msg),
        }
    }
}

impl Client {
    pub fn new(token: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("HTTP 클라이언트 생성 실패");
        Self { http, token }
    }

    pub async fn get(&self, path: &str, params: &[(&str, String)]) -> reqwest::Result<reqwest::Response> {
        self.http
            .get(format!("{BASE}{path}"))
            .bearer_auth(&self.token)
            .query(params)
            .send()
            .await
    }

    async fn get_text(&self, path: &str, params: &[(&str, String)]) -> Result<String, FetchError> {
        let resp = self.get(path, params).await.map_err(|e| FetchError::Other(e.to_string()))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(|e| FetchError::Other(e.to_string()))?;
        match status {
            200..=299 => Ok(body),
            429 => Err(FetchError::RateLimited(retry_at(&body))),
            _ => Err(FetchError::Http(status, body)),
        }
    }

    pub async fn first_device_id(&self) -> Result<Option<String>, FetchError> {
        let body = self.get_text("/devices", &[]).await?;
        let list: DeviceList = serde_json::from_str(&body).map_err(|e| FetchError::Other(e.to_string()))?;
        Ok(list.devices.into_iter().next().map(|d| d.device_id))
    }

    pub async fn data_page(&self, device_id: &str, params: &[(&str, String)]) -> Result<DataPage, FetchError> {
        let body = self.get_text(&format!("/devices/{device_id}/data"), params).await?;
        serde_json::from_str(&body).map_err(|e| FetchError::Other(format!("응답 해석 실패: {e}")))
    }
}

/// 429 본문의 `detail`에서 unix 시각을 꺼낸다. 숫자 또는 숫자가 들어 있는 문자열 둘 다 받는다.
fn retry_at(body: &str) -> Option<i64> {
    let detail = serde_json::from_str::<serde_json::Value>(body).ok()?.get("detail")?.clone();
    match detail {
        serde_json::Value::Number(n) => n.as_f64().map(|v| v as i64),
        serde_json::Value::String(s) => s
            .split(|c: char| !c.is_ascii_digit())
            .filter(|p| p.len() >= 9)
            .find_map(|p| p.parse().ok()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::retry_at;

    #[test]
    fn parses_retry_detail() {
        assert_eq!(retry_at(r#"{"detail": 1796730000}"#), Some(1796730000));
        assert_eq!(retry_at(r#"{"detail": "1796730000.5"}"#), Some(1796730000));
        assert_eq!(retry_at(r#"{"detail": "Request was throttled. Try after 1796730000"}"#), Some(1796730000));
        assert_eq!(retry_at(r#"{"detail": "slow down"}"#), None);
        assert_eq!(retry_at("not json"), None);
    }
}
