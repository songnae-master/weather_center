"use strict";
// 대시보드 차트: 선 그래프, 강수 막대, 바람장미. 모든 차트가 같은 시각(hoverT)을 함께 가리킨다.
/* ---------- 차트 ---------- */
const CHARTS = [
  {
    id: "temp", title: "기온과 이슬점", unit: "°C", decimals: 1, wide: true,
    desc: "두 선이 가까워질수록 공기가 습해요. 기온 선이 이슬점 선에 닿으면 이슬이나 안개가 생길 수 있어요.",
    series: [{ key: "air_temp", label: "기온", color: "--s2" }, { key: "dew_point", label: "이슬점", color: "--s1" }],
    tags: ["[9과17-03]"],
  },
  {
    id: "solar", title: "일사량", unit: "W/m²", decimals: 0, area: true, zero: true,
    desc: "햇빛이 가장 강한 때와 기온이 가장 높은 때를 비교해 보세요. 기온 최고는 보통 일사 최고보다 늦게 와요.",
    series: [{ key: "solar", label: "일사량", color: "--s1" }],
    tags: ["[9과17-01]"],
  },
  {
    id: "rh", title: "상대습도", unit: "%", decimals: 0, fixed: [0, 100],
    desc: "기온이 내려가는 밤과 새벽에 습도가 올라가는지 확인해 보세요.",
    series: [{ key: "rh", label: "상대습도", color: "--s1" }],
    tags: ["[9과17-03]"],
  },
  {
    id: "pressure", title: "기압", unit: "hPa", decimals: 1, minSpan: 4,
    desc: "기압이 계속 내려가면 저기압이 다가오고, 올라가면 고기압이 다가오는 신호예요.",
    series: [{ key: "pressure_hpa", label: "기압", color: "--s1" }],
    tags: ["[9과17-04]"],
  },
  {
    id: "wind", title: "바람 세기", unit: "m/s", decimals: 1, zero: true,
    desc: "평균 풍속과 순간 최대 돌풍을 함께 보여 줘요. 돌풍 14m/s 이상이면 강풍 안전 기준이에요.",
    series: [{ key: "wind_speed", label: "평균 풍속", color: "--s1" }, { key: "gust", label: "돌풍", color: "--s2" }],
    tags: ["[9과17-02]"],
  },
];

function renderCharts() {
  const box = $("charts");
  if (!charts.length) {
    for (const cfg of CHARTS) charts.push(makeLineChart(box, cfg));
    charts.push(makePrecipChart(box));
    charts.push(makeWindRose(box));
    new ResizeObserver(() => redrawAll()).observe(box);
  }
  $("range-note").textContent = range === "24h" ? "5분 간격 원자료" : "1시간 평균 (돌풍은 1시간 최댓값)";
  redrawAll();
}
function redrawAll() { if (data) for (const c of charts) c.draw(); }
function setHover(t) { hoverT = t; for (const c of charts) c.hover(); }

function chartCard(cfg) {
  const legend = el("div", { class: "legend" });
  const plot = el("div", { class: "plot" });
  const tableWrap = el("div", { class: "table-wrap" });
  const card = el("article", { class: "card chart" + (cfg.wide ? " wide" : "") },
    el("h3", { text: `${cfg.title} (${cfg.unit})` }),
    el("p", { class: "desc" }, cfg.desc, " ", ...(cfg.tags || []).map((t) => el("span", { class: "tag", text: t }))),
    legend, plot,
    el("details", { class: "table" }, el("summary", { text: "표로 보기" }), tableWrap));
  return { card, legend, plot, tableWrap };
}

// y축 눈금: 깔끔한 숫자 4~6개
function niceTicks(lo, hi, count = 5) {
  const span = hi - lo || 1;
  const raw = span / count, mag = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * mag).find((s) => span / s <= count + 1);
  const start = Math.floor(lo / step) * step, end = Math.ceil(hi / step) * step;
  const ticks = [];
  for (let v = start; v <= end + step / 2; v += step) ticks.push(Math.round(v * 1e6) / 1e6);
  return ticks;
}

function xTicks(t0, t1) {
  const out = [];
  if (range === "24h") {
    let t = Math.ceil(t0 / 10800) * 10800;
    for (; t <= t1; t += 10800) out.push([t, kstHour(t) + "시"]);
  } else {
    let t = Math.ceil((t0 + 32400) / 86400) * 86400 - 32400; // KST 자정
    for (; t <= t1; t += 86400) out.push([t, md(t)]);
  }
  return out;
}

function makeLineChart(box, cfg) {
  const { card, legend, plot, tableWrap } = chartCard(cfg);
  box.append(card);
  const tip = el("div", { class: "tooltip", hidden: "" });
  let geo = null, layer = null;

  function values(key) { return data.series[key] || []; }
  function idxAt(t) {
    const ts = data.series.t; if (!ts.length || t == null) return -1;
    let lo = 0, hi = ts.length - 1;
    while (hi - lo > 1) { const m = (lo + hi) >> 1; if (ts[m] < t) lo = m; else hi = m; }
    const i = Math.abs(ts[lo] - t) <= Math.abs(ts[hi] - t) ? lo : hi;
    return Math.abs(ts[i] - t) <= data.series.step ? i : -1;
  }

  function draw() {
    const ts = data.series.t, W = Math.max(plot.clientWidth, 280), H = cfg.wide ? 280 : 220;
    const m = { l: 48, r: 14, t: 10, b: 28 };
    const all = cfg.series.flatMap((s) => values(s.key)).filter((v) => v != null);
    plot.replaceChildren();
    if (!ts.length || !all.length) { plot.append(el("p", { class: "muted", text: "이 기간에는 자료가 없어요." })); geo = null; return; }
    let lo = Math.min(...all), hi = Math.max(...all);
    if (cfg.zero) lo = Math.min(0, lo);
    if (cfg.minSpan && hi - lo < cfg.minSpan) { const c = (hi + lo) / 2; lo = c - cfg.minSpan / 2; hi = c + cfg.minSpan / 2; }
    if (cfg.fixed) [lo, hi] = cfg.fixed;
    const yt = niceTicks(lo, hi);
    lo = yt[0]; hi = yt[yt.length - 1];
    const t0 = ts[0], t1 = ts[ts.length - 1];
    const x = (t) => m.l + (t1 === t0 ? 0 : (t - t0) / (t1 - t0)) * (W - m.l - m.r);
    const y = (v) => m.t + (1 - (v - lo) / (hi - lo || 1)) * (H - m.t - m.b);
    geo = { x, y, m, W, H, t0, t1 };

    const s = svg("svg", { viewBox: `0 0 ${W} ${H}`, height: H, tabindex: 0, role: "img", "aria-label": `${cfg.title} 그래프. 표로 보기에서 숫자를 확인할 수 있어요.` });
    for (const v of yt) {
      s.append(svg("line", { x1: m.l, x2: W - m.r, y1: y(v), y2: y(v), stroke: css(v === yt[0] ? "--axis" : "--grid"), "stroke-width": 1 }));
      const tx = svg("text", { x: m.l - 8, y: y(v) + 4, "text-anchor": "end", class: "num" });
      tx.textContent = fmt(v, Number.isInteger(v) ? 0 : 1); s.append(tx);
    }
    for (const [t, label] of xTicks(t0, t1)) {
      const tx = svg("text", { x: x(t), y: H - 6, "text-anchor": "middle" });
      tx.textContent = label; s.append(tx);
    }
    // 측정 누락(간격이 2배 이상)은 선을 끊는다.
    const gap = data.series.step * 2.5;
    for (const ser of cfg.series) {
      const vs = values(ser.key);
      let d = "", prevT = null;
      vs.forEach((v, i) => {
        if (v == null) { prevT = null; return; }
        d += (prevT == null || ts[i] - prevT > gap ? "M" : "L") + x(ts[i]).toFixed(1) + " " + y(v).toFixed(1);
        prevT = ts[i];
      });
      if (cfg.area) {
        const segs = d.split("M").filter(Boolean);
        for (const seg of segs) {
          const pts = seg.split("L");
          const first = pts[0].split(" ")[0], last = pts[pts.length - 1].split(" ")[0];
          s.append(svg("path", { d: `M${first} ${y(lo)} L${seg} L${last} ${y(lo)} Z`, fill: css("--s1-wash") }));
        }
      }
      s.append(svg("path", { d, fill: "none", stroke: css(ser.color), "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }));
      // 앞뒤가 끊긴 외딴 측정값은 선으로 안 보이므로 점으로 찍는다.
      for (const seg of d.split("M").filter(Boolean)) {
        if (seg.includes("L")) continue;
        const [cx, cy] = seg.split(" ");
        s.append(svg("circle", { cx, cy, r: 3, fill: css(ser.color) }));
      }
    }
    layer = svg("g"); s.append(layer);
    s.append(svg("rect", { x: m.l, y: 0, width: W - m.l - m.r, height: H, fill: "transparent" }));
    const pick = (ev) => {
      const r = s.getBoundingClientRect();
      const px = (ev.clientX - r.left) * (W / r.width);
      setHover(t0 + Math.min(1, Math.max(0, (px - m.l) / (W - m.l - m.r))) * (t1 - t0));
      showTip(ev.clientX - r.left, ev.clientY - r.top);
    };
    s.addEventListener("pointermove", pick);
    s.addEventListener("pointerdown", pick);
    s.addEventListener("pointerleave", () => { tip.hidden = true; setHover(null); });
    s.addEventListener("keydown", (ev) => {
      if (ev.key !== "ArrowLeft" && ev.key !== "ArrowRight") return;
      ev.preventDefault();
      let i = idxAt(hoverT); if (i < 0) i = ts.length - 1;
      i = Math.min(ts.length - 1, Math.max(0, i + (ev.key === "ArrowRight" ? 1 : -1)));
      setHover(ts[i]); showTip(x(ts[i]) * plot.clientWidth / W, 40);
    });
    s.addEventListener("blur", () => { tip.hidden = true; setHover(null); });
    plot.append(s, tip);
    renderTable();
    hover();
  }

  function showTip(px, py) {
    const i = idxAt(hoverT);
    if (i < 0) { tip.hidden = true; return; }
    tip.replaceChildren(el("div", { class: "time", text: range === "24h" ? mdh(data.series.t[i]) : mdh(data.series.t[i]) + " (1시간 평균)" }));
    for (const ser of cfg.series) {
      const k = el("i"); k.style.background = `var(${ser.color})`;
      tip.append(el("div", { class: "row" }, k, el("b", { text: fmt(values(ser.key)[i], cfg.decimals) + " " + cfg.unit }), el("span", { class: "muted", text: ser.label })));
    }
    tip.hidden = false;
    const w = tip.offsetWidth, pw = plot.clientWidth;
    tip.style.left = Math.min(pw - w - 4, Math.max(4, px + 14 > pw - w ? px - w - 14 : px + 14)) + "px";
    tip.style.top = Math.max(0, py - 20) + "px";
  }

  function hover() {
    if (!geo || !layer) return;
    layer.replaceChildren();
    const ts = data.series.t;
    let i = idxAt(hoverT);
    const active = i >= 0;
    if (!active) i = ts.length - 1;
    if (active) layer.append(svg("line", { x1: geo.x(ts[i]), x2: geo.x(ts[i]), y1: geo.m.t, y2: geo.H - geo.m.b, stroke: css("--axis"), "stroke-width": 1 }));
    legend.replaceChildren();
    for (const ser of cfg.series) {
      const v = values(ser.key)[i];
      if (v != null) layer.append(svg("circle", { cx: geo.x(ts[i]), cy: geo.y(v), r: 4.5, fill: css(ser.color), stroke: css("--surface"), "stroke-width": 2 }));
      const k = el("i"); k.style.background = `var(${ser.color})`;
      legend.append(el("span", {}, k, ser.label + " ", el("b", { text: fmt(v, cfg.decimals) + " " + cfg.unit })));
    }
    legend.append(el("span", { class: "muted", text: active ? mdh(ts[i]) : "가장 최근" }));
  }

  function renderTable() {
    const ts = data.series.t;
    const head = el("tr", {}, el("th", { text: "시각" }), ...cfg.series.map((s) => el("th", { text: `${s.label} (${cfg.unit})` })));
    const rows = [];
    for (let i = ts.length - 1; i >= 0; i--) {
      rows.push(el("tr", {}, el("td", { text: mdh(ts[i]) }), ...cfg.series.map((s) => el("td", { text: fmt(values(s.key)[i], cfg.decimals) }))));
    }
    tableWrap.replaceChildren(el("table", {}, el("thead", {}, head), el("tbody", {}, ...rows)));
  }
  return { draw, hover };
}

function makePrecipChart(box) {
  const cfg = { title: "강수량", unit: "mm", wide: false,
    desc: "1시간(또는 하루) 동안 내린 비의 양이에요. 기압이 내려간 뒤 비가 오는지 기압 그래프와 비교해 보세요.", tags: ["[9과17-03]", "[9과17-04]"] };
  const { card, legend, plot, tableWrap } = chartCard(cfg);
  box.append(card);
  const tip = el("div", { class: "tooltip", hidden: "" });
  let bars = [];

  function draw() {
    const P = data.precip_bars, W = Math.max(plot.clientWidth, 280), H = 220, m = { l: 48, r: 14, t: 10, b: 28 };
    const vals = P.mm.map((v) => v ?? 0);
    const yt = niceTicks(0, Math.max(1, ...vals), 4);
    const hi = yt[yt.length - 1];
    const n = P.t.length, band = (W - m.l - m.r) / n, bw = Math.min(24, band - 2);
    const y = (v) => m.t + (1 - v / hi) * (H - m.t - m.b);
    const s = svg("svg", { viewBox: `0 0 ${W} ${H}`, height: H, role: "img", "aria-label": "강수량 막대그래프. 표로 보기에서 숫자를 확인할 수 있어요." });
    for (const v of yt) {
      s.append(svg("line", { x1: m.l, x2: W - m.r, y1: y(v), y2: y(v), stroke: css(v === 0 ? "--axis" : "--grid") }));
      const tx = svg("text", { x: m.l - 8, y: y(v) + 4, "text-anchor": "end", class: "num" }); tx.textContent = fmt(v, Number.isInteger(v) ? 0 : 1); s.append(tx);
    }
    bars = [];
    P.t.forEach((t, i) => {
      const cx = m.l + band * (i + 0.5);
      const label = P.step === 3600 ? (i % 3 === 0 ? kstHour(t) + "시" : "") : md(t);
      if (label) { const tx = svg("text", { x: cx, y: H - 6, "text-anchor": "middle" }); tx.textContent = label; s.append(tx); }
      const v = P.mm[i];
      if (v != null && v > 0) {
        const top = y(v), base = y(0), r = Math.min(4, (base - top) / 2), x0 = cx - bw / 2;
        s.append(svg("path", { d: `M${x0} ${base} V${top + r} Q${x0} ${top} ${x0 + r} ${top} H${x0 + bw - r} Q${x0 + bw} ${top} ${x0 + bw} ${top + r} V${base} Z`, fill: css("--s1") }));
      }
      bars.push({ t, v, cx, x0: m.l + band * i, band });
    });
    const hl = svg("g"); s.append(hl);
    const hit = svg("rect", { x: m.l, y: 0, width: W - m.l - m.r, height: H, fill: "transparent" });
    hit.addEventListener("pointermove", (ev) => {
      const r = s.getBoundingClientRect(), px = (ev.clientX - r.left) * (W / r.width);
      const b = bars[Math.min(bars.length - 1, Math.max(0, Math.floor((px - m.l) / band)))];
      setHover(b.t + P.step / 2);
      tip.replaceChildren(el("div", { class: "time", text: P.step === 3600 ? `${mdh(b.t)}부터 1시간` : `${md(b.t)} 하루` }), el("div", { class: "row" }, el("b", { text: b.v == null ? "자료 없음" : fmt(b.v) + " mm" })));
      tip.hidden = false;
      const lx = ev.clientX - r.left;
      tip.style.left = Math.min(plot.clientWidth - tip.offsetWidth - 4, Math.max(4, lx + 14)) + "px";
      tip.style.top = Math.max(0, ev.clientY - r.top - 20) + "px";
    });
    hit.addEventListener("pointerleave", () => { tip.hidden = true; setHover(null); });
    s.append(hit);
    plot.replaceChildren(s, tip);
    draw.hl = hl;
    const total = vals.reduce((a, b) => a + b, 0);
    legend.replaceChildren(el("span", {}, "이 기간 합계 ", el("b", { text: fmt(total) + " mm" })));
    tableWrap.replaceChildren(el("table", {},
      el("thead", {}, el("tr", {}, el("th", { text: P.step === 3600 ? "시각(1시간)" : "날짜" }), el("th", { text: "강수량 (mm)" }))),
      el("tbody", {}, ...P.t.map((t, i) => el("tr", {}, el("td", { text: P.step === 3600 ? mdh(t) : md(t) }), el("td", { text: fmt(P.mm[i]) }))).reverse())));
    hover();
  }
  function hover() {
    const hl = draw.hl; if (!hl) return;
    hl.replaceChildren();
    if (hoverT == null) return;
    const b = bars.find((b) => hoverT >= b.t && hoverT < b.t + data.precip_bars.step);
    if (b) hl.append(svg("rect", { x: b.x0, y: 0, width: b.band, height: 192, fill: css("--s1-wash") }));
  }
  return { draw, hover };
}

function makeWindRose(box) {
  const cfg = { title: "바람장미", unit: "횟수", wide: false,
    desc: "어느 방향에서 바람이 자주 불어왔는지 보여 줘요. 막대가 길수록 그 방향에서 자주 불었어요. 우리나라 겨울에는 북서풍이 많아요.", tags: ["[9과17-02]"] };
  const { card, legend, plot, tableWrap } = chartCard(cfg);
  card.querySelector("h3").textContent = "바람장미 (바람이 불어온 방향)";
  box.append(card);
  const tip = el("div", { class: "tooltip", hidden: "" });
  const NAMES = ["북", "북북동", "북동", "동북동", "동", "동남동", "남동", "남남동", "남", "남남서", "남서", "서남서", "서", "서북서", "북서", "북북서"];

  function draw() {
    const R = data.wind_rose, total = R.total || 1, max = Math.max(1, ...R.counts);
    const size = Math.min(Math.max(plot.clientWidth, 240), 320), rad = size / 2 - 26;
    const s = svg("svg", { viewBox: `${-size / 2} ${-size / 2} ${size} ${size}`, height: size, role: "img", "aria-label": "바람장미. 표로 보기에서 방향별 횟수를 확인할 수 있어요." });
    for (const f of [0.25, 0.5, 0.75, 1]) s.append(svg("circle", { r: rad * f, fill: "none", stroke: css("--grid") }));
    for (const [t, a] of [["북", 0], ["동", 90], ["남", 180], ["서", 270]]) {
      const rr = rad + 14, tx = svg("text", { x: rr * Math.sin(a * Math.PI / 180), y: -rr * Math.cos(a * Math.PI / 180) + 5, "text-anchor": "middle", "font-weight": 700 });
      tx.textContent = t; s.append(tx);
    }
    R.counts.forEach((c, i) => {
      const len = (c / max) * rad, a0 = (i * 22.5 - 9) * Math.PI / 180, a1 = (i * 22.5 + 9) * Math.PI / 180;
      const p = (r, a) => `${(r * Math.sin(a)).toFixed(1)} ${(-r * Math.cos(a)).toFixed(1)}`;
      const path = svg("path", { d: c ? `M0 0 L${p(len, a0)} A${len} ${len} 0 0 1 ${p(len, a1)} Z` : "", fill: css("--s1"), stroke: css("--surface"), "stroke-width": 2 });
      const hitArea = svg("path", { d: `M0 0 L${p(rad, a0)} A${rad} ${rad} 0 0 1 ${p(rad, a1)} Z`, fill: "transparent", tabindex: 0 });
      const show = (ev) => {
        tip.replaceChildren(el("div", { class: "time", text: NAMES[i] + "쪽에서" }), el("div", { class: "row" }, el("b", { text: `${c}회` }), el("span", { class: "muted", text: `전체의 ${fmt(c / total * 100, 0)}%` })));
        tip.hidden = false;
        const r = s.getBoundingClientRect(), pr = plot.getBoundingClientRect();
        const cx = ev?.clientX ?? (r.left + r.width / 2), cy = ev?.clientY ?? (r.top + r.height / 2);
        tip.style.left = Math.min(plot.clientWidth - tip.offsetWidth - 4, cx - pr.left + 12) + "px";
        tip.style.top = Math.max(0, cy - pr.top - 20) + "px";
        path.setAttribute("opacity", "0.75");
      };
      const hide = () => { tip.hidden = true; path.removeAttribute("opacity"); };
      hitArea.addEventListener("pointermove", show); hitArea.addEventListener("focus", () => show());
      hitArea.addEventListener("pointerleave", hide); hitArea.addEventListener("blur", hide);
      s.append(path, hitArea);
    });
    plot.replaceChildren(s, tip);
    const top = R.counts.indexOf(max);
    legend.replaceChildren(el("span", {}, "가장 잦은 방향 ", el("b", { text: R.total ? NAMES[top] + "풍" : "—" })), el("span", {}, "고요(0.3m/s 미만) ", el("b", { text: `${fmt(R.calm / total * 100, 0)}%` })));
    tableWrap.replaceChildren(el("table", {},
      el("thead", {}, el("tr", {}, el("th", { text: "불어온 방향" }), el("th", { text: "횟수" }), el("th", { text: "비율" }))),
      el("tbody", {}, ...NAMES.map((n, i) => el("tr", {}, el("td", { text: n }), el("td", { text: R.counts[i] }), el("td", { text: fmt(R.counts[i] / total * 100, 0) + "%" }))),
        el("tr", {}, el("td", { text: "고요" }), el("td", { text: R.calm }), el("td", { text: fmt(R.calm / total * 100, 0) + "%" })))));
  }
  return { draw, hover() {} };
}

