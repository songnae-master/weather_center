# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## 프로젝트

송내중앙중학교 기상 데이터 수집 시스템 관리 프로젝트. 옥상에 설치한 METER ATMOS 41W 관측기의 데이터를 ZENTRA Cloud에서 받아 학생 탐구 활동·수업용 웹 앱과 기상 대시보드로 활용한다. 교육과정 분석과 수업 적용방안은 [docs/curriculum-plan.md](docs/curriculum-plan.md)에 있다.

- 장비: ATMOS 41W 1대, 높이 200cm, LTE-M → ZENTRA Cloud. 5분 간격 기록, 1시간마다 업로드.
- 위치: 경기 동두천 (37.888, 127.053, 해발 97m).
- ZENTRA Cloud(https://app.zentracloud.io)와 Claude는 같은 학교 업무 계정으로 등록되어 있다. 체험 기간은 2026-12-22 종료 — 이후 API 사용 가능 여부는 요금제에 달려 있다.
- 스택: 백엔드는 Rust(axum), 배포는 Railway(사용자가 이미 쓰는 서버, [Dockerfile](Dockerfile)로 빌드).

## 아키텍처

Rust(axum) 서버 하나가 수집·계산·화면 제공을 모두 맡는다.

- [src/collector.rs](src/collector.rs): 10분마다 마지막 측정 시각부터 지금까지 + 3시간을 `window=<n>h`로 받는다(처음이면 `7d`, `next_token` 페이지 반복). DB가 있으면 시작할 때 DB에서 최근 8일을 불러온 뒤 이어 받는다(빈 구간 자동 보충). DB 저장이 실패하면 같은 구간을 다시 받는다. 429면 `detail`의 시각까지 기다린다. ZENTRA 요청 한도가 기기 단위라서 **화면이 ZENTRA를 직접 부르지 않고 이 수집기만 부르는 구조**를 유지해야 한다.
- [src/store.rs](src/store.rs): 메모리에 최근 8일만 보관(재시작하면 DB에서, DB가 없으면 ZENTRA에서 다시 채움). ZENTRA 항목 이름을 내부 키로 바꾸고(`key_for`), `error_code≠0` 값은 버린다. `/api/dashboard`의 JSON(현재값, 오늘 통계, 안전 기준 판정, 24h 원자료/7d 1시간 평균 시계열, 강수 막대, 바람장미)을 여기서 만든다. 기압은 kPa→hPa로 바꿔 내보낸다.
- [src/weather.rs](src/weather.rs): 기상청 정의의 체감온도(여름 5~9월은 습구온도 기반, 겨울은 바람냉각), 보퍼트 계급, 16방위, 풍향 벡터 평균.
- [src/db.rs](src/db.rs): PostgreSQL(sqlx, `DATABASE_URL`이 있을 때만). ZENTRA 원자료를 오류 값까지 `measurements` 테이블(PK: 기기·시각·항목·포트)에 그대로 쌓고, 다시 받으면 덮어쓴다. 스키마는 [migrations/](migrations/)에 있고 시작할 때 `sqlx::migrate!`로 적용한다(컴파일 때 바이너리에 포함되므로 Dockerfile build 단계에서 복사, [build.rs](build.rs)가 SQL 변경 시 재빌드). 마이그레이션은 추가만 하고, 적용된 SQL 파일은 고치지 않는다(체크섬이 달라져 시작이 실패한다). 쿼리는 빌드 때 DB가 필요 없도록 `query!` 매크로를 쓰지 않는다. 접속은 지연 연결이라 DB가 늦게 떠도 서버·헬스체크는 먼저 뜨고, 수집기가 2분마다 재시도한다.
- [src/zentra.rs](src/zentra.rs): v5 클라이언트. [src/main.rs](src/main.rs): `AppState`, `router()`(테스트도 이것을 쓴다), `static/` 파일 제공(`STATIC_DIR`, 기본 `static`).
- 교육 플랫폼(DB 필요, 설계 근거는 [docs/threat-model.md](docs/threat-model.md)):
  - [src/auth.rs](src/auth.rs): 세션 추출기 `PendingTeacher`(임시 비밀번호 상태 허용)·`Teacher`·`Admin`·`Student`, CSRF 미들웨어(비-GET은 `Origin`이 `PUBLIC_ORIGIN`(없으면 Host)과 같고 JSON일 때만), 메모리 요청 제한(로그인·입장은 **실패만** 센다: 학교 NAT), 관리자 생성(`ADMIN_EMAIL`·`ADMIN_BOOTSTRAP_PASSWORD`, 관리자가 없을 때만, 재설정은 `ADMIN_RESET=1`), 1시간마다 만료 세션·보존 기간(`DATA_RETENTION_DAYS`, 기본 180일) 지난 수업 삭제. 쿠키 `__Host-wc_t`(교사 8h)·`__Host-wc_s`(학생 2h), DB에는 토큰 SHA-256만.
  - [src/account.rs](src/account.rs): 로그인·비밀번호 변경(다른 세션 모두 끊음)·관리자의 교사 추가(임시 비밀번호 72h)·재발급·비활성화·감사 기록 조회.
  - [src/classes.rs](src/classes.rs): 수업(8자 수업코드, 학년도 말 3/1 자동 만료)·학생 입장(모둠 1~8, 번호 1~40, 실명 없음)·'꼬마 기상관측소' 일지(`submissions.payload` JSONB, `deny_unknown_fields`)·다음 날 실측과 예보 채점(최고기온 ±2°C, 비 0.5mm)·CSV(BOM, 수식 무력화). 교사 쿼리는 언제나 `teacher_id` 조건(관리자 예외), 학생의 수업은 세션에서만.
  - [src/photos.rs](src/photos.rs): 학생 하늘 사진(`photos` 테이블, bytea). 화면([static/assets/photos.js](static/assets/photos.js))이 EXIF에서 촬영 설정(촬영 시각·셔터·조리개·ISO·초점거리·노출 보정·플래시·화이트밸런스)만 읽고 사진을 긴 변 1600px JPEG로 다시 그려 base64 JSON으로 보낸다. 서버는 JPEG 구간을 다시 훑어 APPn·COM·EOI 뒤 자료를 지우고(SOF0~2만, 2048px·1.5MB까지) 설정은 `deny_unknown_fields`로 받는다. GPS·기종·일련번호는 받지 않는다. 이 경로만 본문 한도 2.2MB(라우트 레이어). 학생은 자기 모둠 사진만, 수업당 300장, (수업, 모둠)당 시간당 20장.
  - [src/report.rs](src/report.rs): `measurements`(error_code=0)로 KST 일별·월별 통계와 규칙 기반 초안, 월별 10분 캐시. 공개 API는 게시된 달만. 관측 비율 분모는 관측 시작일(12-08)부터.
  - [src/equipment.rs](src/equipment.rs): 동아리 장비 점검(교사 입력), 대시보드에는 마지막 점검일만 공개.
  - 화면: `static/learn/`(학생), `static/teacher/`(교사, 해시 라우팅), `static/reports/`(공개 리포트, `?m=YYYY-MM`, A4 인쇄), `static/privacy.html`. 공용 `common.js`의 `api()`·`el()`(텍스트는 언제나 textContent), 하늘·구름 그림은 `icons.js`.
- 화면: [static/index.html](static/index.html)이 대시보드(빌드 도구 없는 HTML, 차트는 직접 그린 SVG). 스타일·스크립트는 [static/assets/](static/assets/)의 공용 파일(`app.css`, `common.js` 도우미·테마, `charts.js` 차트, `dashboard.js` 페이지 로직)이고, 일반 `<script>`로 순서대로 읽어 최상위 선언을 공유한다. 글꼴 Pretendard는 `assets/fonts/`에서 직접 제공한다(OFL).
- 보안 헤더: [src/main.rs](src/main.rs)의 `with_security_headers`가 모든 응답(404 포함)에 CSP(`self`만, 인라인 스크립트·스타일 금지)·HSTS·nosniff 등을 붙인다. **HTML에 `<script>` 본문, `style=""` 속성, 외부 CDN을 쓰지 않는다**(JS에서 `el.style.x = ...` 대입은 허용된다). `CSP_REPORT_ONLY=1`이면 CSP를 보고 전용으로 바꾼다. 마지막 측정이 3시간보다 오래되면 '데이터가 오래됨' 배지를 띄운다. ZENTRA를 직접 부르는 공개 프록시(`/api/data`, `/api/devices`)와 테스트 페이지는 누구나 기기 호출 한도를 소모할 수 있어 삭제했다. 다시 만들지 않는다. 학교 로고는 `static/logo.png`(또는 `.svg`)에 두면 헤더에 표시되고, 없으면 숨겨진다.
- 안전 기준(폭염 체감 33°C, 돌풍 14m/s, 시간당 강수 30mm, 낙뢰 10km)은 [docs/curriculum-plan.md](docs/curriculum-plan.md)의 예시 값이다. 기준의 80%부터 '주의'. 이 관측기 데이터에는 낙뢰 항목이 없어 '데이터 없음'으로 표시한다.
- 디자인: dataviz 스킬 기준(팔레트 토큰, 2계열 차트는 파랑·주황만, 이중 y축 금지, 모든 차트에 '표로 보기', 동기화된 십자선). 중학생 대상이라 본문 17px, 설명은 쉬운 말과 교육과정 성취기준 태그로 붙인다.
- 환경변수: `ZENTRA_API_TOKEN`(없으면 로컬 키 파일), `ZENTRA_DEVICE_ID`(없으면 첫 기기), `DATABASE_URL`(선택, Railway에서는 `${{Postgres.DATABASE_URL}}` 참조 변수), `PORT`(기본 8080), `STATIC_DIR`, `PUBLIC_ORIGIN`(쉼표로 여러 개, Railway 자체 도메인 `RAILWAY_PUBLIC_DOMAIN`은 자동 허용), `ADMIN_EMAIL`·`ADMIN_BOOTSTRAP_PASSWORD`(sealed)·`ADMIN_RESET`, `DATA_RETENTION_DAYS`.
- Railway 리전은 싱가포르(asia-southeast1)다. 처리방침([static/privacy.html](static/privacy.html))에 국외 보관을 적었다.

## ZENTRA Cloud 2.0 API (실측 확인)

- 이 키는 JWT이며 **v5 API 전용**이다: 베이스 `https://api.zentracloud.io/v5`, 헤더 `Authorization: Bearer <키>`. 구 v4(`zentracloud.com/api/v4`, `Token` 헤더)는 이 키를 거부한다.
- 기기 ID `A4102136` (ATMOS 41W). 데이터는 2026-12-08 15:00 KST부터 5분 간격.
- `GET /v5/devices?expand=max_min_timestamp` → `devices[].data_range.{first,last}_measurement`(unix 초).
- `GET /v5/devices/{id}/data?window=24h` 또는 `?start=...Z&end=...Z`(ISO-8601). 응답은 `values[]`가 측정 시점×항목으로 펼쳐진 평면 배열(`measurement`, `unit`, `value`, `timestamp`, `datetime`, `error_code`, `port_num`)이고, `pagination.next_token`/`next_url`로 다음 페이지를 받는다. `start`도 무시된다(2026-12-09 `start=2026-12-09T00:00:00Z`만 주고 요청했는데 첫 측정부터 반환됨). 구간은 `window`(예: `4h`, `7d`)로 정한다. 응답은 최신 측정이 먼저 온다.
- 측정 항목에 낙뢰(Lightning)는 없다. 기온·최고/최저기온·이슬점·상대습도·수증기압·VPD·기압·풍속·풍향·돌풍·강수·최대강수강도·일사·기준증발산·배터리·신호 등.
- 요청 제한: 엔드포인트별 약 5회 연속 후 분당 1회씩 회복. `/data`는 **기기 단위**라 같은 기기를 읽는 모든 클라이언트가 예산을 공유한다. 429 응답의 `detail`에 다음 허용 시각(unix 초)이 들어 있고 `Retry-After` 헤더는 없다.

## 명령

이 머신에는 cargo가 없다. 빌드·테스트는 Docker로 한다. Railway CLI는 `~/.local/bin/railway`에 있고 이 폴더는 `weather-center` 프로젝트의 `weather_center` 서비스에 연결되어 있다(`main` push 시 자동 배포). 서비스 설정(빌더 Dockerfile, 헬스체크 `/api/status`)은 IaC 파일 [.railway/railway.ts](.railway/railway.ts)에 있다(2026-12-11에 `railway.json`에서 옮김). 바꾸면 `npm install --prefix .railway`(처음 한 번) 뒤 `railway config plan`으로 확인하고 `railway config apply`로 적용한다. 변수는 IaC가 관리하지 않는다(unmanaged): 비밀값은 Railway 변수에만 둔다.

```bash
# 테스트 (target/에 캐시)
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/app/target/cargo-home -v "$PWD":/app -w /app rust:1-slim cargo test
# DB 통합 테스트까지(#[ignore] 테스트 포함, 아래 PostgreSQL 컨테이너가 떠 있어야 한다). 보안 통합 테스트는 src/tests.rs
docker run --rm --network wc-net --user "$(id -u):$(id -g)" -e CARGO_HOME=/app/target/cargo-home -e DATABASE_URL=postgres://postgres:dev@wc-pg:5432/weather -v "$PWD":/app -w /app rust:1-slim cargo test -- --include-ignored
# 테스트 하나만
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/app/target/cargo-home -v "$PWD":/app -w /app rust:1-slim cargo test store::tests::today_sums_precip_and_solar
# 로컬 실행 (static/을 마운트하면 HTML 수정이 새로고침만으로 반영된다)
docker build -t weather-center-test .
docker run --rm -p 127.0.0.1:8080:8080 -v "$PWD/static":/app/static:ro -e ZENTRA_API_TOKEN="$(tr -d '[:space:]' < API_key_Zentracloud.txt)" -e ZENTRA_DEVICE_ID=A4102136 weather-center-test
# PostgreSQL까지 붙여 로컬 실행 (8080·8090은 다른 서비스가 쓰고 있을 수 있다)
docker network create wc-net && docker run -d --name wc-pg --network wc-net -e POSTGRES_PASSWORD=dev -e POSTGRES_DB=weather postgres:16-alpine
docker run --rm --network wc-net -p 127.0.0.1:18090:8080 -e DATABASE_URL=postgres://postgres:dev@wc-pg:5432/weather -e ZENTRA_API_TOKEN="$(tr -d '[:space:]' < API_key_Zentracloud.txt)" -e ZENTRA_DEVICE_ID=A4102136 weather-center-test
# 로그인이 필요한 화면은 playwright-core(~/.npm/_npx 캐시)로 시스템 Chrome을 몰아 확인한다(executablePath: /usr/bin/google-chrome).
# 화면 확인 (headless Chrome)
google-chrome --headless=new --no-sandbox --hide-scrollbars --virtual-time-budget=8000 --window-size=1280,3400 --screenshot=$TMPDIR/shot.png http://localhost:8080/
```

## 규칙

- 상위 워크스페이스 [../CLAUDE.md](../CLAUDE.md)의 "모든 응답은 한국어" 규칙이 적용된다. 그 파일의 "프로젝트는 BioDeck 하나뿐" 안내는 이 디렉터리에 해당하지 않는다.
- git 원격 `origin` = https://github.com/songnae-master/weather_center, 기본 브랜치 `main`.
- [API_key_Zentracloud.txt](API_key_Zentracloud.txt)에 ZENTRA Cloud API 키가 있다. `.gitignore`로 제외되어 있으며 절대 커밋하지 않는다. 키 값을 코드에 하드코딩하거나, 출력하거나, 아티팩트 페이지·db에 넣지 않는다(아티팩트는 공유 대상 누구나 소스를 읽을 수 있다). 런타임에 이 파일 또는 환경변수/CI 시크릿에서 읽는다.
- 학생 수업용 기능은 2022 개정 교육과정 성취기준(특히 3학년 과학 [9과17-01]~[9과17-04])과 연결해 설계한다.
