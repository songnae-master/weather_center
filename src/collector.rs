//! ZENTRA에서 주기적으로 데이터를 받아 Store(와 DB)에 넣는 백그라운드 작업.
//!
//! 마지막으로 받은 측정 시각부터 지금까지를 3시간 겹쳐 받는다(`window=<n>h`). 처음이면 7일치를 받는다.
//! 관측기는 1시간마다 업로드하므로 겹쳐 받아도 같은 시각 값은 덮어쓸 뿐이다.
//! DB가 있으면 시작할 때 DB에서 최근 값을 불러오고 그 뒤부터 이어 받는다. DB 저장에 실패하면
//! 그 수집을 실패로 보고 같은 구간부터 다시 받는다. ZENTRA는 `start`를 무시하므로 구간은 `window`로만 정한다.

use std::{sync::Arc, time::Duration};

use sqlx::PgPool;
use tokio::{sync::RwLock, time::sleep};

use crate::{
    db,
    store::{Store, RETAIN_SECS},
    zentra::{Client, FetchError},
};

const POLL_EVERY: Duration = Duration::from_secs(600);
const MAX_PAGES: usize = 200;
const OVERLAP_HOURS: i64 = 3;

pub async fn run(client: Client, device_id: Option<String>, db: Option<PgPool>, store: Arc<RwLock<Store>>) {
    let device_id = match device_id {
        Some(id) => id,
        None => loop {
            match client.first_device_id().await {
                Ok(Some(id)) => break id,
                Ok(None) => record_error(&store, "ZENTRA 계정에 기기가 없습니다.".into(), None).await,
                Err(e) => record_error(&store, format!("기기 목록 실패: {e}"), Some(&e)).await,
            }
        },
    };
    store.write().await.device_id = Some(device_id.clone());

    // 저장까지 끝난 마지막 측정 시각. 다음에 받을 구간을 여기서 정한다.
    let mut cursor = match &db {
        Some(db) => loop {
            match restore(db, &device_id, &store).await {
                Ok(last) => break last,
                Err(e) => record_error(&store, format!("DB 준비 실패: {e}"), None).await,
            }
        },
        None => None,
    };

    loop {
        let window = window_since(cursor, unix_now());
        match fetch_window(&client, &device_id, &window, db.as_ref(), &store).await {
            Ok(n) => {
                let mut s = store.write().await;
                s.last_success = Some(unix_now());
                s.last_error = None;
                s.ready = true;
                cursor = s.last_ts().or(cursor);
                drop(s);
                println!("수집 완료: window={window}, 값 {n}개");
                sleep(POLL_EVERY).await;
            }
            Err(e) => record_error(&store, format!("수집 실패: {e}"), Some(&e)).await,
        }
    }
}

/// 마이그레이션을 적용하고 최근 8일을 Store에 채운다. DB의 마지막 측정 시각을 돌려준다.
async fn restore(db: &PgPool, device_id: &str, store: &RwLock<Store>) -> Result<Option<i64>, String> {
    db::migrate(db).await.map_err(|e| e.to_string())?;
    let Some(last) = db::last_timestamp(db, device_id).await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let values = db::load_since(db, device_id, last - RETAIN_SECS).await.map_err(|e| e.to_string())?;
    let n = store.write().await.ingest(values);
    println!("DB에서 값 {n}개를 불러왔습니다(마지막 측정 {last}).");
    Ok(Some(last))
}

/// 마지막 측정 시각부터 지금까지에 3시간을 더한 구간. 7일이 넘으면 일 단위로 쓴다.
fn window_since(cursor: Option<i64>, now: i64) -> String {
    let Some(last) = cursor else { return "7d".into() };
    let hours = ((now - last).max(0) + 3599) / 3600 + OVERLAP_HOURS;
    if hours <= 168 {
        format!("{hours}h")
    } else {
        format!("{}d", (hours + 23) / 24)
    }
}

async fn fetch_window(
    client: &Client,
    device_id: &str,
    window: &str,
    db: Option<&PgPool>,
    store: &RwLock<Store>,
) -> Result<usize, FetchError> {
    let mut next_token: Option<String> = None;
    let mut total = 0;
    for _ in 0..MAX_PAGES {
        let mut params = vec![("window", window.to_string())];
        if let Some(t) = &next_token {
            params.push(("next_token", t.clone()));
        }
        let page = loop {
            match client.data_page(device_id, &params).await {
                Ok(p) => break p,
                Err(FetchError::RateLimited(at)) => wait_until(at).await,
                Err(e) => return Err(e),
            }
        };
        let saved = match db {
            Some(db) => db::save(db, device_id, &page.values).await,
            None => Ok(()),
        };
        // DB가 실패해도 화면용 값은 넣어 둔다.
        total += store.write().await.ingest(page.values);
        saved.map_err(|e| FetchError::Other(format!("DB 저장 실패: {e}")))?;
        next_token = page.pagination.and_then(|p| p.next_token).filter(|t| !t.is_empty());
        if next_token.is_none() {
            break;
        }
    }
    Ok(total)
}

async fn record_error(store: &RwLock<Store>, msg: String, err: Option<&FetchError>) {
    eprintln!("{msg}");
    store.write().await.last_error = Some(msg);
    match err {
        Some(FetchError::RateLimited(at)) => wait_until(*at).await,
        _ => sleep(Duration::from_secs(120)).await,
    }
}

async fn wait_until(at: Option<i64>) {
    let secs = at.map_or(65, |t| (t - unix_now()).clamp(5, 600));
    sleep(Duration::from_secs(secs as u64)).await;
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::window_since;

    #[test]
    fn window_covers_gap_plus_overlap() {
        let now = 1796805000;
        assert_eq!(window_since(None, now), "7d");
        assert_eq!(window_since(Some(now - 1800), now), "4h");
        assert_eq!(window_since(Some(now - 50 * 3600), now), "53h");
        assert_eq!(window_since(Some(now - 10 * 86400), now), "11d");
        assert_eq!(window_since(Some(now + 60), now), "3h");
    }
}
