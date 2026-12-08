//! ZENTRA에서 주기적으로 데이터를 받아 Store에 넣는 백그라운드 작업.
//!
//! 시작할 때 7일치를 받고, 이후에는 10분마다 최근 3시간을 다시 받아 합친다
//! (관측기는 1시간마다 업로드하므로 겹쳐 받아도 같은 시각 값은 덮어쓸 뿐이다).

use std::{sync::Arc, time::Duration};

use tokio::{sync::RwLock, time::sleep};

use crate::{
    store::Store,
    zentra::{Client, FetchError},
};

const POLL_EVERY: Duration = Duration::from_secs(600);
const MAX_PAGES: usize = 200;

pub async fn run(client: Client, device_id: Option<String>, store: Arc<RwLock<Store>>) {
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

    let mut window = "7d";
    loop {
        match fetch_window(&client, &device_id, window, &store).await {
            Ok(n) => {
                let mut s = store.write().await;
                s.last_success = Some(unix_now());
                s.last_error = None;
                s.ready = true;
                drop(s);
                println!("수집 완료: window={window}, 값 {n}개");
                window = "3h";
                sleep(POLL_EVERY).await;
            }
            Err(e) => record_error(&store, format!("수집 실패: {e}"), Some(&e)).await,
        }
    }
}

async fn fetch_window(client: &Client, device_id: &str, window: &str, store: &RwLock<Store>) -> Result<usize, FetchError> {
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
        total += store.write().await.ingest(page.values);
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
