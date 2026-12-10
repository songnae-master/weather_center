"use strict";
// 공개 월간 기상 리포트. 게시된 달만 보인다. common.js 다음에 읽는다.
let report = null;

const SAMPLE = "sample";

async function loadList() {
  const msg = $("report-msg");
  let list = [];
  try {
    ({ reports: list } = await api("/api/reports"));
  } catch (err) {
    say(msg, err.message, "error");
  }
  const want = new URLSearchParams(location.search).get("m");
  // 게시된 리포트가 없거나 예시를 고르면 가상 데이터로 만든 예시 리포트를 보여 준다.
  const month = list.some((r) => r.month === want) ? want : want === SAMPLE || !list.length ? SAMPLE : list[0].month;
  $("months").replaceChildren(
    ...list.map((r) => el("li", {}, el("a", { href: "?m=" + r.month, "aria-current": r.month === month ? "page" : null, text: monthLabel(r.month) }))),
    el("li", {}, el("a", { href: "?m=" + SAMPLE, "aria-current": month === SAMPLE ? "page" : null, text: "예시 리포트 (가상 데이터)" })));
  if (month === SAMPLE && !list.length) say(msg, "아직 게시된 리포트가 없어요. 한 달이 지나면 기상 동아리와 선생님이 리포트를 올려요. 아래는 어떻게 보이는지 보여 주는 예시예요.");
  try {
    report = await api(month === SAMPLE ? "/reports/sample.json" : "/api/reports/" + encodeURIComponent(month));
    render();
  } catch (err) {
    say(msg, err.message, "error");
  }
}

const monthLabel = (m) => `${m.slice(0, 4)}년 ${Number(m.slice(5))}월`;
const dayNo = (date) => Number(date.slice(8));

function render() {
  const R = report, S = R.stats;
  $("report").hidden = false;
  $("r-sample").hidden = !R.sample;
  $("r-title").textContent = R.sample ? `예시: ${monthLabel(R.month)} (가상 데이터)` : monthLabel(R.month) + (R.complete ? "" : " (진행 중)");
  $("r-lines").replaceChildren(...R.draft.map((t) => el("li", { text: t })));
  $("r-comment").hidden = !R.comment;
  $("r-comment").textContent = R.comment;
  const stat = (k, v, s) => el("div", { class: "stat" }, el("div", { class: "k", text: k }), el("div", { class: "v", text: v }), el("div", { class: "s", text: s || "" }));
  const at = (p) => p ? `${dayNo(p[1])}일` : "";
  $("r-stats").replaceChildren(
    stat("평균 기온", fmt(S.mean_temp) + "°C"),
    stat("가장 높은 기온", S.max_temp ? fmt(S.max_temp[0]) + "°C" : "—", at(S.max_temp)),
    stat("가장 낮은 기온", S.min_temp ? fmt(S.min_temp[0]) + "°C" : "—", at(S.min_temp)),
    stat("강수량 합계", fmt(S.precip) + "mm", `비·눈 온 날 ${S.rain_days}일`),
    stat("가장 센 순간 바람", S.max_gust ? fmt(S.max_gust[0]) + "m/s" : "—", at(S.max_gust)),
    stat("주로 분 바람", S.prevailing_wind ? S.prevailing_wind + "풍" : "—", "불어온 방향"),
    stat("햇빛 에너지 합계", fmt(S.solar_mj) + "MJ/m²"),
    stat("관측 비율", fmt(S.coverage, 0) + "%", `자료 있는 날 ${S.days_with_data}일`),
  );
  drawTemp();
  drawRain();
}
document.addEventListener("themechange", () => report && render());
$("print-btn").addEventListener("click", () => window.print());

/* ---------- 차트: 1일~말일 축, 표로 보기, 마우스·키보드 툴팁 ---------- */
function niceStep(range, count) {
  const raw = range / count, p = 10 ** Math.floor(Math.log10(raw)), n = raw / p;
  return (n < 1.5 ? 1 : n < 3 ? 2 : n < 7 ? 5 : 10) * p;
}

function chartFrame(box, title, desc, legend, tableHead, tableRows) {
  const plot = el("div", { class: "plot" });
  const tip = el("div", { class: "tooltip", hidden: true });
  plot.append(tip);
  const tbl = el("details", { class: "table" }, el("summary", { text: "표로 보기" }),
    el("div", { class: "table-wrap" }, el("table", {},
      el("thead", {}, el("tr", {}, ...tableHead.map((h) => el("th", { text: h })))),
      el("tbody", {}, ...tableRows.map((r) => el("tr", {}, ...r.map((c) => el("td", { text: c }))))))));
  const parts = [el("h3", { text: title }), el("p", { class: "desc", text: desc })];
  if (legend.length > 1) parts.push(el("div", { class: "legend" }, ...legend.map(([name, color]) => el("span", {}, (() => { const i = el("i"); i.style.background = color; return i; })(), name))));
  box.replaceChildren(...parts, plot, tbl);
  return { plot, tip };
}

function axes(g, m, W, H, days, lo, hi, step, unit) {
  const y = (v) => m.t + (H - m.t - m.b) * (1 - (v - lo) / (hi - lo));
  for (let v = lo; v <= hi + 1e-9; v += step) {
    g.append(svg("line", { x1: m.l, x2: W - m.r, y1: y(v), y2: y(v), stroke: css("--grid") }));
    const t = svg("text", { x: m.l - 8, y: y(v) + 4, "text-anchor": "end" }); t.textContent = fmt(v, step < 1 ? 1 : 0) + unit; g.append(t);
  }
  const x = (d) => m.l + ((W - m.l - m.r) * (d - 0.5)) / days;
  for (const d of [1, 5, 10, 15, 20, 25, days]) {
    const t = svg("text", { x: x(d), y: H - 8, "text-anchor": "middle" }); t.textContent = d + "일"; g.append(t);
  }
  return { x, y };
}

function daysInMonth(m) { const [y, mo] = m.split("-").map(Number); return new Date(Date.UTC(y, mo, 0)).getUTCDate(); }

function hoverLayer(s, plot, tip, m, W, H, days, x, show) {
  const hit = svg("rect", { x: m.l, y: m.t, width: W - m.l - m.r, height: H - m.t - m.b, fill: "transparent" });
  const cross = svg("line", { y1: m.t, y2: H - m.b, stroke: css("--axis"), visibility: "hidden" });
  s.append(cross, hit);
  let cur = null;
  const at = (d) => {
    cur = Math.min(days, Math.max(1, d));
    const lines = show(cur);
    if (!lines) { tip.hidden = true; cross.setAttribute("visibility", "hidden"); return; }
    cross.setAttribute("x1", x(cur)); cross.setAttribute("x2", x(cur)); cross.setAttribute("visibility", "visible");
    tip.replaceChildren(el("div", { class: "time", text: `${Number(report.month.slice(5))}월 ${cur}일` }), ...lines.map(([k, v, c]) => {
      const i = el("i"); i.style.background = c; return el("div", { class: "row" }, i, k + " ", el("b", { text: v }));
    }));
    tip.hidden = false;
    const px = (x(cur) / W) * plot.clientWidth;
    tip.style.left = Math.min(px + 12, plot.clientWidth - tip.offsetWidth - 4) + "px";
    tip.style.top = "8px";
  };
  hit.addEventListener("pointermove", (e) => { const r = s.getBoundingClientRect(); at(Math.round(((e.clientX - r.left) / r.width * W - m.l) / ((W - m.l - m.r) / days) + 0.5)); });
  hit.addEventListener("pointerleave", () => { tip.hidden = true; cross.setAttribute("visibility", "hidden"); });
  s.setAttribute("tabindex", "0");
  s.addEventListener("keydown", (e) => {
    if (e.key === "ArrowRight" || e.key === "ArrowLeft") { e.preventDefault(); at((cur ?? (e.key === "ArrowRight" ? 0 : days + 1)) + (e.key === "ArrowRight" ? 1 : -1)); }
  });
  s.addEventListener("blur", () => { tip.hidden = true; cross.setAttribute("visibility", "hidden"); });
}

function drawTemp() {
  const days = daysInMonth(report.month), D = new Map(report.days.map((d) => [dayNo(d.date), d]));
  const hiC = css("--s2"), loC = css("--s1");
  const { plot, tip } = chartFrame($("c-temp"), "최고기온과 최저기온",
    "날마다 가장 높았던 기온(주황)과 가장 낮았던 기온(파랑)이에요. 두 선 사이가 일교차예요.",
    [["최고기온", hiC], ["최저기온", loC]], ["날짜", "최고(°C)", "최저(°C)", "일교차(°C)"],
    report.days.map((d) => [`${dayNo(d.date)}일`, fmt(d.max_temp), fmt(d.min_temp), d.max_temp != null && d.min_temp != null ? fmt(d.max_temp - d.min_temp) : "—"]));
  const vals = report.days.flatMap((d) => [d.max_temp, d.min_temp]).filter((v) => v != null);
  if (!vals.length) return plot.append(el("p", { class: "muted", text: "기온 자료가 없어요." }));
  const W = Math.max(plot.clientWidth, 300), H = 260, m = { l: 48, r: 12, t: 12, b: 30 };
  const step = niceStep(Math.max(...vals) - Math.min(...vals) || 4, 5);
  const lo = Math.floor(Math.min(...vals) / step) * step, hi = Math.ceil(Math.max(...vals) / step) * step || lo + step;
  const s = svg("svg", { viewBox: `0 0 ${W} ${H}`, height: H, role: "img", "aria-label": "날마다 최고·최저 기온 꺾은선 그래프" });
  const g = svg("g"); s.append(g);
  const { x, y } = axes(g, m, W, H, days, lo, hi, step, "°");
  for (const [key, color] of [["max_temp", hiC], ["min_temp", loC]]) {
    let d = "", prev = false;
    for (let i = 1; i <= days; i++) {
      const v = D.get(i)?.[key];
      if (v == null) { prev = false; continue; }
      d += (prev ? "L" : "M") + x(i) + " " + y(v); prev = true;
      g.append(svg("circle", { cx: x(i), cy: y(v), r: 3.5, fill: color, stroke: css("--surface"), "stroke-width": 2 }));
    }
    g.insertBefore(svg("path", { d, fill: "none", stroke: color, "stroke-width": 2, "stroke-linejoin": "round" }), g.querySelector("circle"));
  }
  hoverLayer(s, plot, tip, m, W, H, days, x, (i) => {
    const d = D.get(i); if (!d) return null;
    return [["최고", fmt(d.max_temp) + "°C", hiC], ["최저", fmt(d.min_temp) + "°C", loC]];
  });
  plot.prepend(s);
}

function drawRain() {
  const days = daysInMonth(report.month), D = new Map(report.days.map((d) => [dayNo(d.date), d]));
  const c = css("--s1");
  const { plot, tip } = chartFrame($("c-rain"), "날마다 강수량",
    "하루 동안 내린 비·눈의 양(mm)이에요. 눈은 녹인 물의 양으로 재요.",
    [["강수량", c]], ["날짜", "강수량(mm)"], report.days.map((d) => [`${dayNo(d.date)}일`, fmt(d.precip)]));
  const W = Math.max(plot.clientWidth, 300), H = 220, m = { l: 48, r: 12, t: 12, b: 30 };
  const max = Math.max(1, ...report.days.map((d) => d.precip));
  const step = niceStep(max, 4), hi = Math.ceil(max / step) * step;
  const s = svg("svg", { viewBox: `0 0 ${W} ${H}`, height: H, role: "img", "aria-label": "날마다 강수량 막대그래프" });
  const g = svg("g"); s.append(g);
  const { x, y } = axes(g, m, W, H, days, 0, hi, step, "");
  const bw = Math.max(3, ((W - m.l - m.r) / days) - 4);
  for (const [i, d] of D) {
    if (!d.precip) continue;
    const top = y(d.precip), base = y(0), h = Math.max(1, base - top), r = Math.min(4, bw / 2, h);
    g.append(svg("path", { d: `M${x(i) - bw / 2} ${base}V${top + r}q0 ${-r} ${r} ${-r}h${bw - 2 * r}q${r} 0 ${r} ${r}V${base}z`, fill: c }));
  }
  g.append(svg("line", { x1: m.l, x2: W - m.r, y1: y(0), y2: y(0), stroke: css("--axis") }));
  hoverLayer(s, plot, tip, m, W, H, days, x, (i) => { const d = D.get(i); return d ? [["강수량", fmt(d.precip) + "mm", c]] : null; });
  plot.prepend(s);
}

loadList();
