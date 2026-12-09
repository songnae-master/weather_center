"use strict";
// 모든 페이지가 쓰는 도우미: DOM·SVG 생성, 숫자·시각 형식, 테마, 로고.
const $ = (id) => document.getElementById(id);
const NS = "http://www.w3.org/2000/svg";
const TZ = "Asia/Seoul";

/* ---------- 로고: logo.png → logo.svg → 없음 ---------- */
(() => {
  const img = $("logo");
  img.addEventListener("load", () => { img.hidden = false; });
  img.addEventListener("error", () => {
    if (!img.dataset.tried) { img.dataset.tried = "1"; img.src = "/logo.svg"; } else img.remove();
  });
})();

/* ---------- 테마 ---------- */
(() => {
  const btn = $("theme-btn");
  let saved = null;
  try { saved = localStorage.getItem("theme"); } catch {}
  if (saved) document.documentElement.dataset.theme = saved;
  const isDark = () => document.documentElement.dataset.theme
    ? document.documentElement.dataset.theme === "dark"
    : matchMedia("(prefers-color-scheme: dark)").matches;
  const label = () => { btn.textContent = isDark() ? "밝은 화면" : "어두운 화면"; };
  btn.addEventListener("click", () => {
    const next = isDark() ? "light" : "dark";
    document.documentElement.dataset.theme = next;
    try { localStorage.setItem("theme", next); } catch {}
    label(); if (data) render();
  });
  label();
})();

/* ---------- 형식 ---------- */
const fmt = (v, d = 1) => v == null || Number.isNaN(v) ? "—" : Number(v).toLocaleString("ko-KR", { minimumFractionDigits: d, maximumFractionDigits: d, useGrouping: false });
const timeOf = (ts, opts) => new Date(ts * 1000).toLocaleString("ko-KR", { timeZone: TZ, ...opts });
const hm = (ts) => timeOf(ts, { hour: "numeric", minute: "2-digit", hour12: false });
const md = (ts) => timeOf(ts, { month: "numeric", day: "numeric" });
const mdh = (ts) => timeOf(ts, { month: "numeric", day: "numeric", hour: "numeric", minute: "2-digit", hour12: false });
const kstHour = (ts) => Number(timeOf(ts, { hour: "numeric", hour12: false }).replace(/\D/g, "")) % 24;
function el(tag, attrs = {}, ...children) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (k === "class") n.className = v; else if (k === "text") n.textContent = v; else n.setAttribute(k, v);
  }
  for (const c of children) if (c != null) n.append(c);
  return n;
}
function svg(tag, attrs = {}) {
  const n = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
  return n;
}
const css = (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

