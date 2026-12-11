"use strict";
// 하늘 사진 공용: EXIF에서 촬영 설정만 읽기, 사진 줄이기, 설정·도움말 표시. common.js, icons.js 다음에 읽는다.
// GPS·기종·일련번호·소유자 같은 다른 EXIF 항목은 읽지도 보내지도 않는다. 올리는 사진은 캔버스로 다시 그려 메타데이터가 없다.

const PHOTO_KINDS = [
  ["cloud", "구름", "구름 모양·높이"], ["night_sky", "밤하늘", "달·별·행성"],
  ["sky", "노을·하늘", "하늘 색·햇무리"], ["other", "기타", "비·눈·안개 등"],
];
const PHOTO_KIND_LABEL = Object.fromEntries(PHOTO_KINDS.map(([k, n]) => [k, n]));

/** 종류별 다음 촬영 도움말 */
const PHOTO_TIPS = {
  cloud: "구름은 밝아서 자동으로도 잘 찍혀요. 하늘이 하얗게 날아가면 노출 보정을 -0.7 정도로 낮춰 보세요. 건물이나 산을 함께 넣으면 구름 높이를 비교하기 좋아요.",
  night_sky: "휴대폰을 삼각대나 벽에 고정하고 야간 모드나 '프로(전문가)' 모드에서 셔터를 1~10초로 길게 해 보세요. ISO를 올리면 밝아지지만 자글자글한 잡음도 늘어요. 2~3초 타이머를 쓰면 누를 때 흔들리지 않아요.",
  sky: "해를 직접 보거나 찍지 말고 해를 옆이나 뒤에 두세요. 노을은 노출 보정을 조금 낮추면 색이 더 진하게 나와요.",
  other: "같은 자리, 같은 방향에서 시간을 바꿔 찍으면 날씨 변화를 비교하기 좋아요.",
};

/* ---------- EXIF: 촬영 설정만 ---------- */
/** JPEG 파일(ArrayBuffer)에서 허용한 촬영 설정만 꺼낸다. 없거나 읽을 수 없으면 빈 객체. */
function readCameraSettings(buf) {
  try {
    const v = new DataView(buf);
    if (v.getUint16(0) !== 0xFFD8) return {};
    let i = 2;
    while (i + 4 <= v.byteLength) {
      if (v.getUint8(i) !== 0xFF) return {};
      const m = v.getUint8(i + 1), len = v.getUint16(i + 2);
      if (m === 0xDA || m === 0xD9) return {};
      // APP1 "Exif\0\0"
      if (m === 0xE1 && v.getUint32(i + 4) === 0x45786966 && v.getUint16(i + 8) === 0) return parseExif(v, i + 10);
      i += 2 + len;
    }
  } catch { /* 깨진 파일: 직접 입력하게 둔다 */ }
  return {};
}

function parseExif(v, base) {
  const le = v.getUint16(base) === 0x4949;
  const u16 = (o) => v.getUint16(base + o, le), u32 = (o) => v.getUint32(base + o, le), s32 = (o) => v.getInt32(base + o, le);
  if (u16(2) !== 42) return {};
  const ifd = (off) => {
    const tags = new Map();
    for (let k = 0, n = u16(off); k < n; k++) { const e = off + 2 + k * 12; tags.set(u16(e), { type: u16(e + 2), count: u32(e + 4), at: e + 8 }); }
    return tags;
  };
  const ptr = ifd(u32(4)).get(0x8769); // Exif 하위 IFD
  if (!ptr) return {};
  const tags = ifd(u32(ptr.at));
  const SIZE = { 2: 1, 3: 2, 4: 4, 5: 8, 10: 8 };
  const get = (tag) => {
    const t = tags.get(tag);
    if (!t || !SIZE[t.type]) return null;
    const at = SIZE[t.type] * t.count > 4 ? u32(t.at) : t.at;
    switch (t.type) {
      case 2: { let s = ""; for (let k = 0; k < Math.min(t.count, 32); k++) { const c = v.getUint8(base + at + k); if (!c) break; s += String.fromCharCode(c); } return s; }
      case 3: return u16(at);
      case 4: return u32(at);
      case 5: { const d = u32(at + 4); return d ? u32(at) / d : null; }
      case 10: { const d = s32(at + 4); return d ? s32(at) / d : null; }
    }
    return null;
  };
  const num = (x, lo, hi) => (typeof x === "number" && Number.isFinite(x) && x >= lo && x <= hi ? x : null);
  const out = {};
  const date = get(0x9003); // DateTimeOriginal "YYYY:MM:DD HH:MM:SS"
  const dm = typeof date === "string" && date.match(/^(\d{4}):(\d{2}):(\d{2}) (\d{2}):(\d{2})/);
  if (dm) out.taken_at = `${dm[1]}-${dm[2]}-${dm[3]}T${dm[4]}:${dm[5]}`;
  out.exposure_time = num(get(0x829A), 1e-5, 3600);
  out.f_number = num(get(0x829D), 0.5, 64);
  out.iso = num(get(0x8827), 1, 1e6);
  out.focal_length = num(get(0x920A), 0.5, 2000);
  out.focal_length_35mm = num(get(0xA405), 1, 5000);
  out.exposure_bias = num(get(0x9204), -10, 10);
  const flash = get(0x9209);
  out.flash = typeof flash === "number" ? (flash & 1) === 1 : null;
  const wb = get(0xA403);
  out.white_balance = wb === 0 ? "auto" : wb === 1 ? "manual" : null;
  return out;
}

/* ---------- 사진 줄이기 ---------- */
/** 긴 변 1600px JPEG로 다시 그린다(EXIF 방향은 브라우저가 반영, 메타데이터는 남지 않음). */
async function shrinkPhoto(file) {
  let bmp;
  try {
    bmp = await createImageBitmap(file, { imageOrientation: "from-image" });
  } catch {
    throw new Error("이 사진은 열 수 없어요. 휴대폰에서 JPG로 저장한 사진을 골라 주세요.");
  }
  for (const [side, q] of [[1600, 0.85], [1600, 0.72], [1280, 0.72], [1024, 0.7]]) {
    const k = Math.min(1, side / Math.max(bmp.width, bmp.height));
    const c = document.createElement("canvas");
    c.width = Math.max(1, Math.round(bmp.width * k));
    c.height = Math.max(1, Math.round(bmp.height * k));
    c.getContext("2d").drawImage(bmp, 0, 0, c.width, c.height);
    const blob = await new Promise((r) => c.toBlob(r, "image/jpeg", q));
    if (blob && blob.size <= 1_400_000) return blob;
  }
  throw new Error("사진이 너무 커요. 다른 사진을 골라 주세요.");
}

const blobToDataUrl = (blob) => new Promise((ok, fail) => {
  const r = new FileReader();
  r.onload = () => ok(r.result);
  r.onerror = () => fail(new Error("사진을 읽지 못했어요."));
  r.readAsDataURL(blob);
});

/* ---------- 표시 ---------- */
/** 셔터 속도(초) → "1/250초", "2초" */
function shutterText(t) {
  if (t == null) return null;
  if (t < 0.3) return `1/${Math.round(1 / t)}초`;
  return `${Number(t.toFixed(1))}초`;
}
/** "1/250", "1/250s", "2", "2.5초" → 초 */
function parseShutter(s) {
  s = String(s || "").trim().replace(/\s|초|s$/gi, "");
  if (!s) return null;
  const frac = s.match(/^(\d+(?:\.\d+)?)\/(\d+(?:\.\d+)?)$/);
  const t = frac ? Number(frac[1]) / Number(frac[2]) : Number(s);
  return Number.isFinite(t) && t > 0 ? t : NaN;
}

function settingsParts(st = {}) {
  const parts = [];
  if (st.exposure_time != null) parts.push(["셔터", shutterText(st.exposure_time)]);
  if (st.f_number != null) parts.push(["조리개", `f/${st.f_number}`]);
  if (st.iso != null) parts.push(["ISO", String(st.iso)]);
  if (st.focal_length != null || st.focal_length_35mm != null) {
    const real = st.focal_length != null ? `${st.focal_length}mm` : "";
    const eq = st.focal_length_35mm != null ? `35mm 환산 ${st.focal_length_35mm}mm` : "";
    parts.push(["초점거리", real && eq ? `${real} (${eq})` : real || eq]);
  }
  if (st.exposure_bias != null) parts.push(["노출 보정", `${st.exposure_bias > 0 ? "+" : ""}${st.exposure_bias}EV`]);
  if (st.flash != null) parts.push(["플래시", st.flash ? "켬" : "끔"]);
  if (st.white_balance) parts.push(["화이트밸런스", st.white_balance === "auto" ? "자동" : "수동"]);
  return parts;
}

/** 이 사진의 설정을 보고 다음 촬영에 할 일 하나 */
function photoAdvice(kind, st = {}) {
  const t = st.exposure_time, iso = st.iso;
  if (kind === "night_sky") {
    if (t != null && t < 1 / 4) return "셔터가 짧아 별이 어둡게 나왔을 수 있어요. 휴대폰을 고정하고 셔터를 1초 이상으로 길게 해 보세요.";
    if (iso != null && iso >= 3200) return "ISO가 높아 잡음이 많을 수 있어요. 셔터를 더 길게 하고 ISO를 낮춰 보세요.";
    if (st.flash) return "밤하늘은 플래시가 닿지 않아요. 플래시를 끄고 찍어 보세요.";
  } else {
    if (t != null && t >= 1 / 30) return "셔터가 느려 흔들릴 수 있어요. 휴대폰을 두 손으로 꼭 잡거나 기대어 찍어 보세요.";
    if (st.flash) return "하늘은 플래시가 닿지 않아요. 플래시를 끄면 색이 더 자연스러워요.";
  }
  return null;
}

/** 사진 카드. src는 이미지 주소, head는 제목 옆 글, extra는 아래에 붙일 요소 */
function photoCard(p, src, head, extra) {
  const st = p.settings || {};
  const parts = settingsParts(st);
  const advice = photoAdvice(p.kind, st);
  const taken = st.taken_at ? `${dateLabel(st.taken_at.slice(0, 10))} ${st.taken_at.slice(11)} 촬영` : `${mdh(p.created_at)} 올림`;
  return el("article", { class: "card photo" },
    el("a", { href: src, target: "_blank", rel: "noopener" },
      el("img", { src, alt: `${PHOTO_KIND_LABEL[p.kind] || "하늘"} 사진${p.caption ? ": " + p.caption : ""}`, loading: "lazy", width: p.width, height: p.height })),
    el("div", { class: "entry-head" }, el("h3", { text: PHOTO_KIND_LABEL[p.kind] || "사진" }), el("span", { class: "muted", text: head ? `${head} · ${taken}` : taken })),
    p.caption ? el("p", { text: p.caption }) : null,
    parts.length
      ? el("dl", { class: "photo-settings" }, ...parts.map(([k, v]) => el("div", {}, el("dt", { text: k }), el("dd", { text: v }))))
      : el("p", { class: "hint", text: "촬영 설정 정보가 없는 사진이에요." }),
    advice ? el("p", { class: "photo-advice", text: "다음에는: " + advice }) : null,
    extra || null);
}
