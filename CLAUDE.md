# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 프로젝트

송내중앙중학교 기상 데이터 수집 시스템 관리 프로젝트. 옥상에 설치한 METER ATMOS 41W 관측기의 데이터를 ZENTRA Cloud에서 받아 학생 탐구 활동·수업용 웹 앱과 기상 대시보드로 활용한다. 교육과정 분석과 수업 적용방안은 [docs/curriculum-plan.md](docs/curriculum-plan.md)에 있다.

- 장비: ATMOS 41W 1대, 높이 200cm, LTE-M → ZENTRA Cloud. 5분 간격 기록, 1시간마다 업로드.
- 위치: 경기 동두천 (37.888, 127.053, 해발 97m).
- ZENTRA Cloud(https://app.zentracloud.io)와 Claude는 같은 학교 업무 계정으로 등록되어 있다. 체험 기간은 2026-12-22 종료 — 이후 API 사용 가능 여부는 요금제에 달려 있다.
- 스택: 백엔드는 Rust(axum), 배포는 Railway(사용자가 이미 쓰는 서버, [Dockerfile](Dockerfile)로 빌드).

## 현재 코드: ZENTRA API 테스트 서버

[src/main.rs](src/main.rs) 하나에 서버가 있고, 테스트 페이지 [static/index.html](static/index.html)은 `include_str!`로 바이너리에 포함된다(페이지를 고치면 다시 빌드해야 한다).

- `GET /api/devices`, `GET /api/data`는 ZENTRA 응답(상태 코드·본문)을 그대로 넘기는 프록시다.
- 환경변수: `ZENTRA_API_TOKEN`(없으면 로컬 키 파일), `ZENTRA_DEVICE_ID`(기본 기기 ID, 선택), `PORT`(기본 8080).

## ZENTRA Cloud 2.0 API (실측 확인)

- 이 키는 JWT이며 **v5 API 전용**이다: 베이스 `https://api.zentracloud.io/v5`, 헤더 `Authorization: Bearer <키>`. 구 v4(`zentracloud.com/api/v4`, `Token` 헤더)는 이 키를 거부한다.
- 기기 ID `A4102136` (ATMOS 41W). 데이터는 2026-12-08 15:00 KST부터 5분 간격.
- `GET /v5/devices?expand=max_min_timestamp` → `devices[].data_range.{first,last}_measurement`(unix 초).
- `GET /v5/devices/{id}/data?window=24h` 또는 `?start=...Z&end=...Z`(ISO-8601). 응답은 `values[]`가 측정 시점×항목으로 펼쳐진 평면 배열(`measurement`, `unit`, `value`, `timestamp`, `datetime`, `error_code`, `port_num`)이고, `pagination.next_token`/`next_url`로 다음 페이지를 받는다. `start`/`end` 조회 시 `end`가 반영되지 않는 것처럼 보였다(재확인 필요).
- 측정 항목에 낙뢰(Lightning)는 없다. 기온·최고/최저기온·이슬점·상대습도·수증기압·VPD·기압·풍속·풍향·돌풍·강수·최대강수강도·일사·기준증발산·배터리·신호 등.
- 요청 제한: 엔드포인트별 약 5회 연속 후 분당 1회씩 회복. `/data`는 **기기 단위**라 같은 기기를 읽는 모든 클라이언트가 예산을 공유한다. 429 응답의 `detail`에 다음 허용 시각(unix 초)이 들어 있고 `Retry-After` 헤더는 없다.

## 명령

이 머신에는 cargo와 Railway CLI가 없다. 빌드와 실행은 Docker로 한다.

```bash
docker build -t weather-center-test .
docker run --rm -p 8080:8080 -e ZENTRA_API_TOKEN=... -e ZENTRA_DEVICE_ID=A4102136 weather-center-test
# Cargo.lock 갱신
docker run --rm -v "$PWD":/app -w /app rust:1-slim cargo generate-lockfile
```

## 규칙

- 상위 워크스페이스 [../CLAUDE.md](../CLAUDE.md)의 "모든 응답은 한국어" 규칙이 적용된다. 그 파일의 "프로젝트는 BioDeck 하나뿐" 안내는 이 디렉터리에 해당하지 않는다.
- git 원격 `origin` = https://github.com/songnae-master/weather_center, 기본 브랜치 `main`.
- [API_key_Zentracloud.txt](API_key_Zentracloud.txt)에 ZENTRA Cloud API 키가 있다. `.gitignore`로 제외되어 있으며 절대 커밋하지 않는다. 키 값을 코드에 하드코딩하거나, 출력하거나, 아티팩트 페이지·db에 넣지 않는다(아티팩트는 공유 대상 누구나 소스를 읽을 수 있다). 런타임에 이 파일 또는 환경변수/CI 시크릿에서 읽는다.
- 학생 수업용 기능은 2022 개정 교육과정 성취기준(특히 3학년 과학 [9과17-01]~[9과17-04])과 연결해 설계한다.
