"use strict";
// 하늘·구름 그림(48×48 SVG). common.js 다음에 읽는다.
const SKY = [
  ["clear", "맑음"], ["few", "구름 조금"], ["many", "구름 많음"], ["overcast", "흐림"], ["rain", "비"], ["snow", "눈"],
];
const CLOUDS = [
  ["cumulus", "적운", "뭉게구름"], ["stratus", "층운", "안개처럼 낮게 깔림"], ["cirrus", "권운", "새털처럼 높고 가늚"],
  ["cumulonimbus", "적란운", "소나기·천둥 구름"], ["nimbostratus", "난층운", "비를 오래 뿌리는 구름"],
  ["none", "구름 없음", ""], ["unsure", "잘 모르겠음", ""],
];
const SKY_LABEL = Object.fromEntries(SKY);
const CLOUD_LABEL = Object.fromEntries(CLOUDS.map(([k, n]) => [k, n]));

function weatherIcon(kind) {
  const s = svg("svg", { viewBox: "0 0 48 48", "aria-hidden": "true" });
  const sun = (cx, cy, r) => {
    s.append(svg("circle", { cx, cy, r, fill: "var(--s2)" }));
    for (let i = 0; i < 8; i++) {
      const a = (i * Math.PI) / 4, r1 = r + 3, r2 = r + 7;
      s.append(svg("line", { x1: cx + r1 * Math.cos(a), y1: cy + r1 * Math.sin(a), x2: cx + r2 * Math.cos(a), y2: cy + r2 * Math.sin(a), stroke: "var(--s2)", "stroke-width": 2.5, "stroke-linecap": "round" }));
    }
  };
  const cloud = (dx, dy, k, fill = "var(--unknown)") =>
    s.append(svg("path", { d: "M14 36h22a8 8 0 0 0 0-16 11 11 0 0 0-21-2 9 9 0 0 0-1 18z", fill, transform: `translate(${dx} ${dy}) scale(${k})`, stroke: "var(--surface)", "stroke-width": 1.5 }));
  const drops = (sym) => {
    for (const x of [16, 24, 32]) {
      if (sym === "rain") s.append(svg("line", { x1: x, y1: 38, x2: x - 3, y2: 45, stroke: "var(--s1)", "stroke-width": 2.5, "stroke-linecap": "round" }));
      else s.append(svg("circle", { cx: x - 1, cy: 42, r: 2.2, fill: "var(--s1)" }));
    }
  };
  const line = (x1, y1, x2, y2, w = 3) => s.append(svg("line", { x1, y1, x2, y2, stroke: "var(--unknown)", "stroke-width": w, "stroke-linecap": "round" }));
  switch (kind) {
    case "clear": sun(24, 24, 9); break;
    case "few": sun(18, 18, 7); cloud(6, 8, 0.8); break;
    case "many": sun(14, 14, 6); cloud(2, 4, 1); break;
    case "overcast": cloud(-4, -4, 0.85, "var(--muted)"); cloud(4, 4, 1); break;
    case "rain": case "nimbostratus": cloud(0, -6, 1, kind === "rain" ? "var(--unknown)" : "var(--muted)"); drops("rain"); break;
    case "snow": cloud(0, -6, 1); drops("snow"); break;
    case "cumulus": case "cloud": cloud(-6, 2, 0.75); cloud(10, 6, 0.6); break;
    case "night_sky":
      s.append(svg("path", { d: "M30 8a14 14 0 1 0 10 24A12 12 0 0 1 30 8z", fill: "var(--s1)" }));
      for (const [x, y, r] of [[10, 10, 2], [18, 30, 1.6], [8, 38, 1.4], [40, 10, 1.6]]) s.append(svg("circle", { cx: x, cy: y, r, fill: "var(--warning)" }));
      break;
    case "sky":
      s.append(svg("path", { d: "M12 34a12 12 0 0 1 24 0z", fill: "var(--s2)" }));
      line(4, 36, 44, 36, 3);
      for (const a of [-150, -120, -90, -60, -30]) {
        const r = (a * Math.PI) / 180;
        s.append(svg("line", { x1: 24 + 16 * Math.cos(r), y1: 34 + 16 * Math.sin(r), x2: 24 + 21 * Math.cos(r), y2: 34 + 21 * Math.sin(r), stroke: "var(--s2)", "stroke-width": 2.5, "stroke-linecap": "round" }));
      }
      break;
    case "stratus": line(6, 20, 42, 20, 5); line(4, 28, 40, 28, 5); line(8, 36, 44, 36, 5); break;
    case "cirrus":
      for (const [y, x] of [[14, 6], [24, 12], [34, 4]]) s.append(svg("path", { d: `M${x} ${y + 6} q12 -10 34 -6`, fill: "none", stroke: "var(--unknown)", "stroke-width": 2.5, "stroke-linecap": "round" }));
      break;
    case "cumulonimbus":
      s.append(svg("path", { d: "M8 12h32l-6 6c4 3 5 9 2 13h4a6 6 0 0 1 0 12H10a7 7 0 0 1-1-14c-2-5 1-10 5-11z", fill: "var(--muted)" }));
      break;
    case "none": s.append(svg("circle", { cx: 24, cy: 24, r: 14, fill: "none", stroke: "var(--axis)", "stroke-width": 2.5, "stroke-dasharray": "4 4" })); break;
    default: {
      const t = svg("text", { x: 24, y: 32, "text-anchor": "middle", "font-size": 24, "font-weight": 800, fill: "var(--muted)" });
      t.textContent = "?"; s.append(t);
    }
  }
  return s;
}

/** 라디오 버튼 묶음(그림 + 이름 + 설명) */
function choiceGroup(box, name, items, onChange) {
  box.replaceChildren(...items.map(([value, label, sub]) =>
    el("label", { class: "choice" },
      el("input", { type: "radio", name, value, required: true, onchange: onChange }),
      el("span", {}, weatherIcon(value), label, sub ? el("small", { text: sub }) : null))));
}
const checked = (name) => document.querySelector(`input[name="${name}"]:checked`)?.value;
