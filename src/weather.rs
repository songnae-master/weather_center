//! 기상 파생값 계산. 학생 설명과 맞추기 위해 기상청(KMA) 정의를 따른다.

/// 기상청 여름철 체감온도(5~9월). Stull(2011) 습구온도 추정식을 쓴다.
pub fn feels_like_summer(t: f64, rh: f64) -> f64 {
    let tw = t * (0.151977 * (rh + 8.313659).sqrt()).atan() + (t + rh).atan() - (rh - 1.67633).atan()
        + 0.00391838 * rh.powf(1.5) * (0.023101 * rh).atan()
        - 4.686035;
    -0.2442 + 0.55399 * tw + 0.45535 * t - 0.0022 * tw * tw + 0.00278 * tw * t + 3.0
}

/// 기상청 겨울철 체감온도(바람냉각). 기온 10°C 이하, 풍속 4.8km/h 이상에서만 정의된다.
pub fn wind_chill(t: f64, wind_ms: f64) -> Option<f64> {
    let v = wind_ms * 3.6;
    if t > 10.0 || v < 4.8 {
        return None;
    }
    let p = v.powf(0.16);
    Some(13.12 + 0.6215 * t - 11.37 * p + 0.3965 * p * t)
}

/// 계절에 맞는 체감온도. 정의 범위 밖이면 기온을 그대로 돌려준다.
pub fn feels_like(t: f64, rh: Option<f64>, wind_ms: Option<f64>, month: u32) -> f64 {
    if (5..=9).contains(&month) {
        if let Some(rh) = rh {
            return feels_like_summer(t, rh);
        }
    } else if let Some(wc) = wind_ms.and_then(|w| wind_chill(t, w)) {
        return wc;
    }
    t
}

const BEAUFORT: [(f64, &str); 12] = [
    (0.3, "고요"),
    (1.6, "실바람"),
    (3.4, "남실바람"),
    (5.5, "산들바람"),
    (8.0, "건들바람"),
    (10.8, "흔들바람"),
    (13.9, "된바람"),
    (17.2, "센바람"),
    (20.8, "큰바람"),
    (24.5, "큰센바람"),
    (28.5, "노대바람"),
    (32.7, "왕바람"),
];

/// 보퍼트 풍력 계급(0~12)과 우리말 이름.
pub fn beaufort(wind_ms: f64) -> (u8, &'static str) {
    for (i, (limit, name)) in BEAUFORT.iter().enumerate() {
        if wind_ms < *limit {
            return (i as u8, name);
        }
    }
    (12, "싹쓸바람")
}

const COMPASS16: [&str; 16] = [
    "북", "북북동", "북동", "동북동", "동", "동남동", "남동", "남남동", "남", "남남서", "남서", "서남서", "서", "서북서",
    "북서", "북북서",
];

/// 풍향 각도(바람이 불어오는 방향)를 16방위 이름으로.
pub fn compass16(deg: f64) -> &'static str {
    let i = ((deg.rem_euclid(360.0) + 11.25) / 22.5) as usize % 16;
    COMPASS16[i]
}

/// 풍향 평균은 각도를 그대로 평균내면 안 된다(350°와 10°의 평균은 0°). 단위벡터로 평균한다.
pub fn mean_direction(degs: impl IntoIterator<Item = f64>) -> Option<f64> {
    let (mut x, mut y, mut n) = (0.0, 0.0, 0);
    for d in degs {
        let r = d.to_radians();
        x += r.sin();
        y += r.cos();
        n += 1;
    }
    if n == 0 || (x.abs() < 1e-9 && y.abs() < 1e-9) {
        return None;
    }
    Some(x.atan2(y).to_degrees().rem_euclid(360.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summer_feels_like_is_hotter_when_humid() {
        // 기상청 체감온도 표: 기온 33°C, 습도 70% → 약 35°C대
        let fl = feels_like_summer(33.0, 70.0);
        assert!((34.0..37.0).contains(&fl), "{fl}");
        assert!(feels_like_summer(33.0, 90.0) > feels_like_summer(33.0, 40.0));
    }

    #[test]
    fn wind_chill_matches_kma_table() {
        // 기상청 표: -10°C, 20km/h → 약 -17.9°C
        let wc = wind_chill(-10.0, 20.0 / 3.6).unwrap();
        assert!((wc - -17.9).abs() < 0.2, "{wc}");
        assert_eq!(wind_chill(15.0, 5.0), None);
        assert_eq!(wind_chill(0.0, 1.0), None);
    }

    #[test]
    fn feels_like_picks_season() {
        assert_eq!(feels_like(5.0, Some(70.0), Some(0.5), 12), 5.0);
        assert!(feels_like(-5.0, Some(70.0), Some(5.0), 1) < -5.0);
        assert!(feels_like(30.0, Some(80.0), None, 7) > 30.0);
    }

    #[test]
    fn beaufort_levels() {
        assert_eq!(beaufort(0.1), (0, "고요"));
        assert_eq!(beaufort(1.0), (1, "실바람"));
        assert_eq!(beaufort(14.0), (7, "센바람"));
        assert_eq!(beaufort(40.0), (12, "싹쓸바람"));
    }

    #[test]
    fn compass_names() {
        assert_eq!(compass16(0.0), "북");
        assert_eq!(compass16(359.0), "북");
        assert_eq!(compass16(315.0), "북서");
        assert_eq!(compass16(180.0), "남");
        assert_eq!(compass16(78.0), "동북동");
        assert_eq!(compass16(80.0), "동");
    }

    #[test]
    fn direction_mean_wraps_north() {
        let m = mean_direction([350.0, 10.0]).unwrap();
        assert!(m < 0.5 || m > 359.5, "{m}");
        assert_eq!(mean_direction([]), None);
    }
}
