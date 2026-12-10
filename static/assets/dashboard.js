"use strict";
// 대시보드 페이지: 데이터 불러오기와 화면 구성. common.js, charts.js 다음에 읽는다.
let range = "24h", data = null, hoverT = null;
const charts = [];

/* ---------- 데이터 ---------- */
async function load() {
  document.body.classList.add("loading");
  try {
    const res = await fetch("/api/dashboard?range=" + range, { cache: "no-store" });
    const body = await res.json();
    if (!res.ok) throw new Error(body.error || "HTTP " + res.status);
    data = body;
    render();
  } catch (err) {
    if (!data) { $("empty").hidden = false; $("empty").textContent = "데이터를 불러오지 못했습니다: " + err.message; }
  } finally {
    document.body.classList.remove("loading");
  }
}

function render() {
  $("device-id").textContent = data.collector?.device_id || "—";
  if (!data.latest_ts) {
    $("empty").hidden = false;
    $("empty").textContent = data.collector?.last_error
      ? "관측 데이터를 받지 못했습니다: " + data.collector.last_error
      : "관측 데이터를 모으는 중입니다. 잠시 후 새로고침해 주세요.";
    $("content").hidden = true;
    return;
  }
  $("empty").hidden = true;
  $("content").hidden = false;
  renderHeader(); renderHero(); renderSafety(); renderTiles(); renderCharts(); renderDevice();
}

function renderHeader() {
  $("last-time").textContent = timeOf(data.latest_ts, { month: "long", day: "numeric", weekday: "short", hour: "numeric", minute: "2-digit", hour12: false });
  const mins = Math.round((Date.now() / 1000 - data.latest_ts) / 60);
  $("last-ago").textContent = mins < 1 ? "방금 전" : mins < 90 ? `${mins}분 전` : `${Math.round(mins / 60)}시간 전`;
  // 관측기는 1시간마다 올리므로 3시간 넘게 새 값이 없으면 수집이 멈춘 것으로 본다.
  const stale = $("stale");
  stale.hidden = mins <= 180;
  stale.title = "관측기나 서버 수집이 멈췄을 수 있어요. 화면의 값은 마지막으로 받은 값이에요.";
  $("last-ago").title = "관측기는 1시간마다 한 번에 올려 보내요. 그래서 최대 1시간쯤 늦을 수 있어요.";
}

function renderHero() {
  const L = data.latest, T = data.today;
  const hv = $("hero-temp");
  hv.replaceChildren(fmt(L.air_temp), el("span", { class: "unit", text: "°C" }));
  $("hero-feels").textContent = fmt(L.feels_like) + "°C";
  $("hero-max").textContent = T.max_temp ? `${fmt(T.max_temp.value)}°C (${hm(T.max_temp.ts)})` : "—";
  $("hero-min").textContent = T.min_temp ? `${fmt(T.min_temp.value)}°C (${hm(T.min_temp.ts)})` : "—";
  $("sentence").textContent = describe(L);
}

// 중학생이 읽기 쉬운 한 문장 날씨 요약
function describe(L) {
  const parts = [];
  if (L.wind_speed != null) {
    parts.push(L.wind_speed < 0.3 ? "바람은 거의 없고" : `${L.wind_dir_name}쪽에서 ${L.beaufort.name}(초속 ${fmt(L.wind_speed)}m)이 불고`);
  }
  if (L.rh != null) {
    const feel = L.rh >= 80 ? "꽤 습한 편" : L.rh >= 60 ? "조금 촉촉한 편" : L.rh >= 40 ? "알맞은 편" : "건조한 편";
    parts.push(`습도는 ${fmt(L.rh, 0)}%로 ${feel}이에요`);
  }
  let s = "지금은 " + parts.join(", ") + ".";
  if (L.precip_1h > 0) s += ` 최근 1시간 동안 비가 ${fmt(L.precip_1h)}mm 내렸어요.`;
  if (L.pressure_3h_hpa != null && Math.abs(L.pressure_3h_hpa) >= 1) {
    s += L.pressure_3h_hpa < 0
      ? " 3시간 사이 기압이 내려가고 있어서 날씨가 흐려질 수 있어요."
      : " 3시간 사이 기압이 올라가고 있어서 날씨가 맑아지는 쪽이에요.";
  }
  return s;
}

/* ---------- 안전 ---------- */
const STATUS = {
  good: { label: "안전", color: "--good", icon: "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Zm-1.2 14.2-4-4 1.4-1.4 2.6 2.6 5.6-5.6 1.4 1.4-7 7Z" },
  warning: { label: "주의", color: "--warning", icon: "M12 2 1 21h22L12 2Zm1 15h-2v-2h2v2Zm0-4h-2V9h2v4Z" },
  critical: { label: "위험", color: "--critical", icon: "M7.9 2h8.2L22 7.9v8.2L16.1 22H7.9L2 16.1V7.9L7.9 2ZM13 17v-2h-2v2h2Zm0-4V7h-2v6h2Z" },
  unknown: { label: "데이터 없음", color: "--unknown", icon: "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20Zm1 16h-2v-2h2v2Zm1.1-7.4-.9.9c-.7.7-1.2 1.3-1.2 2.5h-2v-.5c0-1.1.4-2.1 1.2-2.8l1.2-1.3a2 2 0 1 0-3.4-1.4H7a5 5 0 1 1 7.1 4.6Z" },
};
function renderSafety() {
  const box = $("safety");
  box.replaceChildren(...data.safety.map((s) => {
    const st = STATUS[s.status] || STATUS.unknown;
    const icon = svg("svg", { viewBox: "0 0 24 24", "aria-hidden": "true" });
    icon.append(svg("path", { d: st.icon, fill: `var(${st.color})` }));
    const valueText = s.value == null ? "" : ` 지금 ${fmt(s.value)}${s.unit}`;
    const body = el("div", { class: "safe-body" },
      el("div", { text: `기준: ${s.rule}.${valueText}` }),
      s.status === "critical" || s.status === "warning" ? el("div", { class: "act", text: "조치: " + s.action }) : null,
      s.note ? el("div", { text: s.note }) : null);
    return el("div", { class: "safe-item", role: "group", "aria-label": `${s.name} ${st.label}` },
      icon,
      el("div", { class: "safe-head" }, el("h3", { text: s.name }), el("span", { class: "safe-state", text: st.label })),
      body);
  }));
}

/* ---------- 지표 타일 ---------- */
function tile({ label, value, unit, sub, extra, explain, tags }) {
  const v = el("div", { class: "tile-value" }, value, el("span", { class: "unit", text: unit }));
  const main = extra ? el("div", { class: "tile-row" }, extra, el("div", {}, v, el("div", { class: "tile-sub", text: sub }))) : el("div", {}, v, el("div", { class: "tile-sub", text: sub }));
  const det = el("details", { class: "explain" }, el("summary", { text: "알아보기" }));
  for (const p of explain) det.append(el("p", { text: p }));
  if (tags) det.append(el("p", {}, ...tags.map((t) => el("span", { class: "tag", text: t }))));
  return el("article", { class: "card tile" }, el("div", { class: "tile-label", text: label }), main, det);
}

function compassSvg(deg) {
  const s = svg("svg", { class: "compass", viewBox: "-32 -32 64 64", role: "img", "aria-label": deg == null ? "풍향 없음" : `풍향 ${Math.round(deg)}도` });
  s.append(svg("circle", { r: 28, fill: "none", stroke: css("--grid"), "stroke-width": 2 }));
  for (const [t, x, y] of [["북", 0, -18], ["동", 19, 5], ["남", 0, 25], ["서", -19, 5]]) {
    const tx = svg("text", { x, y, "text-anchor": "middle", "font-size": 10, fill: css("--muted") });
    tx.textContent = t; s.append(tx);
  }
  if (deg != null) {
    // 화살표는 바람이 '불어 가는' 쪽을 가리킨다(불어오는 방향 + 180°).
    const g = svg("g", { transform: `rotate(${deg + 180})` });
    g.append(svg("path", { d: "M0 -22 L6 4 L0 0 L-6 4 Z", fill: css("--s1") }));
    s.append(g);
  }
  return s;
}

function renderTiles() {
  const L = data.latest, T = data.today;
  const p3 = L.pressure_3h_hpa;
  const trend = p3 == null ? "3시간 변화 자료 없음" : p3 <= -1 ? `3시간 전보다 ${fmt(Math.abs(p3))} 내려감 ↓` : p3 >= 1 ? `3시간 전보다 ${fmt(p3)} 올라감 ↑` : `3시간 동안 거의 그대로 (${p3 > 0 ? "+" : ""}${fmt(p3)})`;
  $("tiles").replaceChildren(
    tile({
      label: "상대습도", value: fmt(L.rh, 0), unit: "%",
      sub: `수증기압 ${fmt(L.vapor_pressure, 2)} kPa`,
      explain: ["공기가 지금 품을 수 있는 수증기의 최대량 중 실제로 얼마나 들어 있는지를 %로 나타낸 값이에요. 100%면 공기가 수증기로 꽉 찬(포화) 상태라 이슬이나 안개가 생겨요.",
        "같은 수증기량이라도 기온이 내려가면 상대습도는 올라가요. 그래서 새벽에 습도가 가장 높아요."],
      tags: ["과학 3", "[9과17-03]"],
    }),
    tile({
      label: "이슬점", value: fmt(L.dew_point), unit: "°C",
      sub: L.air_temp != null && L.dew_point != null ? `기온과 ${fmt(L.air_temp - L.dew_point)}°C 차이` : "",
      explain: ["공기를 식혔을 때 수증기가 물방울로 바뀌기 시작하는 온도예요. 기온이 이슬점까지 내려가면 풀잎에 이슬이 맺히거나 안개가 생겨요.",
        "기온과 이슬점의 차이가 작을수록 습한 공기예요. 아래 '기온과 이슬점' 그래프에서 두 선 사이 간격을 살펴보세요."],
      tags: ["과학 3", "[9과17-03]"],
    }),
    tile({
      label: "기압", value: fmt(L.pressure_hpa), unit: "hPa", sub: trend,
      explain: ["우리 머리 위 공기가 누르는 힘이에요. 일기도와 같은 단위인 헥토파스칼(hPa)로 보여 줘요. 관측기 높이(해발 97m)에서 잰 값이라 해면기압보다 약 11hPa 낮아요.",
        "기압이 몇 시간 동안 계속 내려가면 저기압이 다가온다는 신호예요. 흐리고 비가 올 가능성이 커져요."],
      tags: ["과학 3", "[9과17-04]", "과학 1 · 기체의 압력"],
    }),
    tile({
      label: "바람", value: fmt(L.wind_speed), unit: "m/s",
      sub: L.wind_speed == null ? "" : `${L.wind_dir_name}풍 · ${L.beaufort.name} (풍력 ${L.beaufort.level}) · 돌풍 ${fmt(L.gust)} m/s`,
      extra: compassSvg(L.wind_dir),
      explain: ["풍속은 1초 동안 공기가 움직인 거리예요. '북서풍'은 북서쪽에서 불어오는 바람이에요. 나침반의 화살표는 바람이 불어 가는 쪽을 가리켜요.",
        "돌풍은 짧은 순간 가장 세게 분 바람이에요. 관측기가 지상 2m에 있어서 기상청 발표(10m 높이)보다 약하게 나올 수 있어요."],
      tags: ["과학 3", "[9과17-02]"],
    }),
    tile({
      label: "일사량", value: fmt(L.solar, 0), unit: "W/m²",
      sub: `오늘 누적 ${fmt(T.solar_mj, 2)} MJ/m²`,
      explain: ["햇빛이 땅 1m²에 1초 동안 주는 에너지(W/m²)예요. 맑은 날 한낮에는 수백 W/m²까지 올라가고 밤에는 0이에요.",
        "하루 동안 받은 에너지를 모두 더한 값이 누적 일사량(MJ/m²)이에요. 태양광 발전량을 어림할 때도 써요."],
      tags: ["과학 3", "[9과17-01]", "기술·가정"],
    }),
    tile({
      label: "강수량", value: fmt(T.precip), unit: "mm",
      sub: `오늘 자정부터 · 최근 1시간 ${fmt(L.precip_1h)} mm`,
      explain: ["내린 비(또는 녹은 눈)가 흘러가지 않고 고였다면 몇 mm 높이가 되는지를 나타내요.",
        "시간당 30mm 이상이면 매우 강한 비예요. 관측기는 빗방울을 직접 세어 강수량을 잽니다."],
      tags: ["과학 3", "[9과17-03]"],
    }),
  );
}

/* ---------- 용어 사전 ---------- */
const GLOSSARY = [
  ["기온 (°C)", "햇빛을 가린 그늘에서 잰 공기의 온도. 관측기는 지면에서 2m 높이에서 재요."],
  ["체감온도 (°C)", "사람이 실제로 느끼는 온도. 여름엔 습도, 겨울엔 바람을 반영해 기상청 식으로 계산해요."],
  ["상대습도 (%)", "공기가 최대로 품을 수 있는 수증기량 중 실제 수증기량의 비율. 100%면 포화 상태예요."],
  ["이슬점 (°C)", "공기를 식혔을 때 수증기가 물방울로 바뀌기 시작하는 온도."],
  ["수증기압 (kPa)", "공기 속 수증기만이 누르는 압력. 수증기가 많을수록 커요."],
  ["기압 (hPa)", "공기의 무게가 누르는 힘. 1hPa = 100Pa. 해수면 평균은 약 1013hPa예요."],
  ["풍향", "바람이 '불어오는' 방향. 북서풍은 북서쪽에서 불어오는 바람이에요."],
  ["풍속·돌풍 (m/s)", "풍속은 평균 바람 세기, 돌풍은 순간 가장 센 바람. 1m/s ≈ 시속 3.6km."],
  ["보퍼트 풍력 계급", "바람 세기를 0(고요)부터 12(싹쓸바람)까지 나눈 단계. 나뭇잎·나뭇가지 움직임으로도 알 수 있어요."],
  ["일사량 (W/m², MJ/m²)", "햇빛 에너지. W/m²는 지금 순간의 세기, MJ/m²는 하루 동안 모인 총량이에요."],
  ["강수량 (mm)", "내린 비가 고였을 때의 깊이. 1mm면 1m² 넓이에 물 1L가 내린 것과 같아요."],
  ["kPa와 hPa", "관측기는 kPa로 기록해요. 1kPa = 10hPa이라서, 일기도와 맞추려고 hPa로 바꿔 보여 줘요."],
];
$("glossary").replaceChildren(...GLOSSARY.flatMap(([t, d]) => [el("div", {}, el("dt", { text: t }), el("dd", { text: d }))]));

/* ---------- 장비 ---------- */
function renderDevice() {
  const D = data.device, C = data.collector;
  const items = [
    ["배터리", D.battery_pct == null ? "—" : fmt(D.battery_pct, 0) + "%", `전압 ${fmt(D.battery_v, 2)}V. 태양광으로 충전돼요. 낮에는 오르고 밤에는 내려가요.`],
    ["통신 신호", D.signal == null ? "—" : fmt(D.signal, 0) + "%", "LTE-M으로 1시간마다 데이터를 올려 보내요."],
    ["기울기", D.tilt == null ? "—" : fmt(D.tilt) + "°", D.tilt != null && D.tilt > 2 ? "수평에서 기울어져 있어요. 강수·일사 값이 틀릴 수 있으니 점검이 필요해요." : "수평이 잘 맞아 있어요. 기울면 강수·일사 측정이 부정확해져요."],
    ["서버 수집", C.last_error ? "오류" : "정상", C.last_error ? C.last_error : `마지막 수집 ${C.last_success ? hm(C.last_success) : "—"}. 서버가 10분마다 새 자료를 확인해요.`],
  ];
  if (equipment) {
    const E = equipment;
    items.push(E.checked_on
      ? ["동아리 장비 점검", dateLabel(E.checked_on), (E.issues ? `문제 ${E.issues}건이 기록되어 있어요. ` : "") + (E.overdue ? `점검할 때가 지났어요(권장 ${dateLabel(E.next_due)}).` : `다음 점검 권장일은 ${dateLabel(E.next_due)}이에요. 석 달마다 점검해요.`)]
      : ["동아리 장비 점검", "기록 없음", "기상 동아리가 석 달마다 배터리·강수 센서·수평·오염을 점검해요."]);
  }
  $("device").replaceChildren(...items.map(([t, v, p]) => el("div", { class: "card" }, el("div", { class: "tile-label", text: t }), el("div", { class: "v", text: v }), el("p", { text: p }))));
}

let equipment = null;
api("/api/equipment/latest").then((e) => { equipment = e; if (data) renderDevice(); }).catch(() => {});

/* ---------- 기간 선택, 자동 새로고침 ---------- */
document.querySelectorAll(".seg button").forEach((b) => b.addEventListener("click", () => {
  if (range === b.dataset.range) return;
  range = b.dataset.range;
  document.querySelectorAll(".seg button").forEach((x) => x.setAttribute("aria-pressed", String(x === b)));
  load();
}));
document.addEventListener("themechange", () => { if (data) render(); });
load();
setInterval(load, 5 * 60 * 1000);
setInterval(() => data && renderHeader(), 60 * 1000);
