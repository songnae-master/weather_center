"use strict";
// 모든 페이지가 쓰는 도우미: DOM·SVG 생성, 숫자·시각 형식, 테마, 로고, API 호출.
const $ = (id) => document.getElementById(id);
const NS = "http://www.w3.org/2000/svg";
const TZ = "Asia/Seoul";

/* ---------- 로고: logo.png → logo.svg → 없음 ---------- */
(() => {
  const img = $("logo");
  if (!img) return;
  img.addEventListener("load", () => { img.hidden = false; });
  img.addEventListener("error", () => {
    if (!img.dataset.tried) { img.dataset.tried = "1"; img.src = "/logo.svg"; } else img.remove();
  });
})();

/* ---------- 테마: 바뀌면 document에 "themechange" 이벤트를 보낸다 ---------- */
(() => {
  let saved = null;
  try { saved = localStorage.getItem("theme"); } catch {}
  if (saved) document.documentElement.dataset.theme = saved;
  const btn = $("theme-btn");
  if (!btn) return;
  const isDark = () => document.documentElement.dataset.theme
    ? document.documentElement.dataset.theme === "dark"
    : matchMedia("(prefers-color-scheme: dark)").matches;
  const label = () => { btn.textContent = isDark() ? "밝은 화면" : "어두운 화면"; };
  btn.addEventListener("click", () => {
    const next = isDark() ? "light" : "dark";
    document.documentElement.dataset.theme = next;
    try { localStorage.setItem("theme", next); } catch {}
    label();
    document.dispatchEvent(new Event("themechange"));
  });
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { label(); document.dispatchEvent(new Event("themechange")); });
  label();
})();

/* ---------- 지금 페이지를 내비게이션에 표시 ---------- */
document.querySelectorAll(".site-nav a").forEach((a) => {
  const here = location.pathname.replace(/index\.html$/, "");
  if (a.getAttribute("href") === here) a.setAttribute("aria-current", "page");
});

/* ---------- 형식 ---------- */
const fmt = (v, d = 1) => v == null || Number.isNaN(v) ? "—" : Number(v).toLocaleString("ko-KR", { minimumFractionDigits: d, maximumFractionDigits: d, useGrouping: false });
const timeOf = (ts, opts) => new Date(ts * 1000).toLocaleString("ko-KR", { timeZone: TZ, ...opts });
const hm = (ts) => timeOf(ts, { hour: "numeric", minute: "2-digit", hour12: false });
const md = (ts) => timeOf(ts, { month: "numeric", day: "numeric" });
const mdh = (ts) => timeOf(ts, { month: "numeric", day: "numeric", hour: "numeric", minute: "2-digit", hour12: false });
const kstHour = (ts) => Number(timeOf(ts, { hour: "numeric", hour12: false }).replace(/\D/g, "")) % 24;
/** KST 오늘 날짜 "YYYY-MM-DD" (offsetDays만큼 앞뒤로) */
const kstDate = (offsetDays = 0) => new Date(Date.now() + 9 * 3600e3 + offsetDays * 86400e3).toISOString().slice(0, 10);
/** "2026-12-09" → "12월 9일" */
const dateLabel = (s) => { const [, m, d] = s.split("-").map(Number); return `${m}월 ${d}일`; };

/* ---------- DOM ---------- */
// 텍스트는 언제나 textContent로 넣는다(사용자 입력을 HTML로 해석하지 않는다).
function el(tag, attrs = {}, ...children) {
  const n = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue;
    if (k === "class") n.className = v; else if (k === "text") n.textContent = v;
    else if (k.startsWith("on")) n.addEventListener(k.slice(2), v);
    else n.setAttribute(k, v === true ? "" : v);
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

/* ---------- API ---------- */
class ApiError extends Error {
  constructor(status, body) { super(body?.error || `요청이 실패했습니다(${status}).`); this.status = status; this.code = body?.code; }
}
/** JSON API 호출. body가 있으면 POST로 보낸다. 실패하면 ApiError를 던진다. */
async function api(path, body) {
  const opts = { credentials: "same-origin", cache: "no-store", headers: {} };
  if (body !== undefined) {
    opts.method = "POST";
    opts.headers["Content-Type"] = "application/json";
    opts.body = JSON.stringify(body);
  }
  const res = await fetch(path, opts);
  const data = await res.json().catch(() => null);
  if (!res.ok) throw new ApiError(res.status, data);
  return data;
}

/** 폼 아래 안내 문구. kind: "error" | "ok" | "" */
function say(node, text, kind = "") {
  node.textContent = text;
  node.className = "msg" + (kind ? " " + kind : "");
  node.hidden = !text;
}
