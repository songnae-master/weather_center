"use strict";
// 배움터(학생): 수업코드 입장 → 관측 일지 쓰기 → 우리 모둠 일지와 예보 결과. common.js, icons.js 다음에 읽는다.

/* ---------- 입장 ---------- */
$("join-group").append(...Array.from({ length: 8 }, (_, i) => el("option", { value: i + 1, text: `${i + 1}모둠` })));
$("join-no").append(el("option", { value: "", text: "고르지 않음" }), ...Array.from({ length: 40 }, (_, i) => el("option", { value: i + 1, text: `${i + 1}번` })));

$("join-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const code = $("join-code").value.trim();
  if (!code) return say($("join-msg"), "수업코드를 적어 주세요.", "error");
  const no = $("join-no").value;
  try {
    await api("/api/learn/join", { code, group_no: Number($("join-group").value), student_no: no ? Number(no) : null });
    say($("join-msg"), "");
    start();
  } catch (err) {
    say($("join-msg"), err.message, "error");
  }
});

$("leave-btn").addEventListener("click", async () => {
  await api("/api/learn/leave", {}).catch(() => {});
  showJoin();
});

function showJoin() {
  $("journal-view").hidden = true;
  $("join-view").hidden = false;
  $("join-code").focus();
}

/* ---------- 일지 ---------- */
async function start() {
  let me;
  try {
    me = await api("/api/learn/me");
  } catch {
    return showJoin();
  }
  $("who").textContent = `${me.class_title} · ${me.group_no}모둠${me.student_no ? ` ${me.student_no}번` : ""}`;
  $("join-view").hidden = true;
  $("journal-view").hidden = false;
  loadDay();
  loadEntries();
  loadPhotos();
}

const dates = Array.from({ length: 8 }, (_, i) => kstDate(-i));
$("j-date").append(...dates.map((d, i) => el("option", { value: d, text: dateLabel(d) + (i === 0 ? " (오늘)" : i === 1 ? " (어제)" : "") })));
$("j-date").addEventListener("change", loadDay);
choiceGroup($("sky-choices"), "sky", SKY);
choiceGroup($("cloud-choices"), "cloud", CLOUDS);
choiceGroup($("fc-choices"), "fc", SKY);

function nextDayLabel() {
  const [y, m, d] = $("j-date").value.split("-").map(Number);
  const next = new Date(Date.UTC(y, m - 1, d + 1)).toISOString().slice(0, 10);
  return dateLabel(next);
}

async function loadDay() {
  const date = $("j-date").value;
  $("fc-legend").textContent = `${nextDayLabel()} 날씨 예보`;
  const facts = $("facts");
  facts.replaceChildren();
  $("facts-note").textContent = "불러오는 중…";
  try {
    const { stats: s } = await api("/api/learn/day?date=" + encodeURIComponent(date));
    if (!s) {
      $("facts-note").textContent = "이날은 관측 자료가 없어요. 눈으로 본 것을 중심으로 적어 주세요.";
      return;
    }
    const item = (k, v) => el("div", {}, el("dt", { text: k }), el("dd", { text: v }));
    facts.append(
      item("최고기온", fmt(s.max_temp) + "°C"),
      item("최저기온", fmt(s.min_temp) + "°C"),
      item("강수량", fmt(s.precip) + "mm"),
      item("주로 분 바람", s.wind_dir_name ? s.wind_dir_name + "풍" : "—"),
      item("햇빛 에너지", fmt(s.solar_mj) + "MJ/m²"),
    );
    $("facts-note").textContent = date === kstDate()
      ? `오늘은 아직 지나는 중이라 지금까지의 값이에요(관측 비율 ${fmt(s.coverage, 0)}%). 관측기는 1시간마다 값을 올려요.`
      : `관측 비율 ${fmt(s.coverage, 0)}%. 바람은 '불어온' 방향이에요(북풍 = 북쪽에서 불어온 바람).`;
  } catch (err) {
    if (err.status === 401) return showJoin();
    $("facts-note").textContent = err.message;
  }
}

$("journal-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const msg = $("journal-msg");
  const sky = checked("sky"), cloud = checked("cloud"), fc = checked("fc");
  const temp = $("j-fc-temp").valueAsNumber;
  if (!sky) return say(msg, "하늘 상태를 골라 주세요.", "error");
  if (!cloud) return say(msg, "구름 모양을 골라 주세요. 모르면 '잘 모르겠음'을 고르세요.", "error");
  if (!fc) return say(msg, "다음 날 날씨 예보를 골라 주세요.", "error");
  if (!Number.isFinite(temp)) return say(msg, "예상 최고기온을 숫자로 적어 주세요.", "error");
  const btn = e.submitter; if (btn) btn.disabled = true;
  try {
    await api("/api/learn/journal", {
      date: $("j-date").value, sky, cloud,
      cloud_note: $("j-cloud-note").value, observation: $("j-observation").value,
      forecast: { weather: fc, max_temp: temp },
    });
    say(msg, "일지를 제출했어요. 아래 '우리 모둠 일지'에서 확인할 수 있어요.", "ok");
    $("j-cloud-note").value = ""; $("j-observation").value = "";
    loadEntries();
  } catch (err) {
    if (err.status === 401) return showJoin();
    say(msg, err.message, "error");
  } finally {
    if (btn) btn.disabled = false;
  }
});

/* ---------- 우리 모둠 일지 ---------- */
function scoreBadges(sc) {
  if (!sc || sc.status === "pending") return [el("span", { class: "badge", text: "채점 기다리는 중" })];
  if (sc.status === "no_data") return [el("span", { class: "badge", text: "관측 자료가 부족해 채점 못 함" })];
  return [
    el("span", { class: "badge " + (sc.temp_hit ? "hit" : "miss"), text: `최고기온 ${sc.temp_hit ? "맞음" : "틀림"} (실제 ${fmt(sc.actual_max)}°C)` }),
    el("span", { class: "badge " + (sc.rain_hit ? "hit" : "miss"), text: `비 ${sc.rain_hit ? "맞음" : "틀림"} (실제 ${fmt(sc.actual_precip)}mm)` }),
  ];
}

function entryCard(s, showGroup = false) {
  const j = s.journal;
  const head = `${dateLabel(j.date)} 관측` + (showGroup ? ` · ${s.group_no}모둠${s.student_no ? ` ${s.student_no}번` : ""}` : "");
  return el("article", { class: "card entry" },
    el("div", { class: "entry-head" }, el("h3", { text: head }), el("span", { class: "muted", text: mdh(s.created_at) + " 제출" })),
    el("p", { text: `하늘: ${SKY_LABEL[j.sky]} · 구름: ${CLOUD_LABEL[j.cloud]}${j.cloud_note ? ` (${j.cloud_note})` : ""}` }),
    j.observation ? el("p", { text: j.observation }) : null,
    el("p", { text: `예보(${s.score?.target ? dateLabel(s.score.target) : "다음 날"}): ${SKY_LABEL[j.forecast.weather]}, 최고 ${fmt(j.forecast.max_temp)}°C` }),
    el("div", { class: "actions" }, ...scoreBadges(s.score)));
}

async function loadEntries() {
  const box = $("entries");
  try {
    const { submissions } = await api("/api/learn/journal");
    box.replaceChildren(...(submissions.length ? submissions.map((s) => entryCard(s)) : [el("p", { class: "muted", text: "아직 제출한 일지가 없어요. 위에서 첫 일지를 써 보세요." })]));
  } catch (err) {
    if (err.status === 401) return showJoin();
    box.replaceChildren(el("p", { class: "msg error", text: err.message }));
  }
}

/* ---------- 하늘 사진 ---------- */
choiceGroup($("p-kind"), "pkind", PHOTO_KINDS, () => { $("p-tip").textContent = "도움말: " + PHOTO_TIPS[checked("pkind")]; });
let photoData = null; // 줄인 사진의 data: URL

const SETTING_INPUTS = ["p-taken", "p-shutter", "p-fnum", "p-iso", "p-focal", "p-focal35", "p-bias", "p-flash", "p-wb"];
function fillSettings(st) {
  const set = (id, v) => { $(id).value = v == null ? "" : String(v); };
  set("p-taken", st.taken_at);
  set("p-shutter", st.exposure_time == null ? null : st.exposure_time < 0.3 ? `1/${Math.round(1 / st.exposure_time)}` : Number(st.exposure_time.toFixed(1)));
  set("p-fnum", st.f_number == null ? null : Number(st.f_number.toFixed(1)));
  set("p-iso", st.iso);
  set("p-focal", st.focal_length == null ? null : Number(st.focal_length.toFixed(1)));
  set("p-focal35", st.focal_length_35mm);
  set("p-bias", st.exposure_bias == null ? null : Number(st.exposure_bias.toFixed(2)));
  set("p-flash", st.flash);
  set("p-wb", st.white_balance);
}

$("p-file").addEventListener("change", async () => {
  const file = $("p-file").files[0];
  const msg = $("photo-msg");
  photoData = null;
  $("p-preview").hidden = true;
  if (!file) return;
  say(msg, "사진을 준비하는 중…");
  try {
    const st = readCameraSettings(await file.arrayBuffer());
    fillSettings(st);
    const found = Object.values(st).filter((v) => v != null).length;
    $("p-exif-note").textContent = found
      ? "사진 속 정보로 채웠어요. 틀린 값은 고쳐 주세요."
      : "이 사진에는 촬영 설정 정보가 없어요(메신저로 받은 사진 등). 알면 직접 적고, 모르면 비워 두세요.";
    photoData = await blobToDataUrl(await shrinkPhoto(file));
    $("p-preview").src = photoData;
    $("p-preview").hidden = false;
    say(msg, "");
  } catch (err) {
    say(msg, err.message, "error");
  }
});

function readSettings() {
  const num = (id) => { const v = $(id).value.trim(); return v === "" ? null : Number(v); };
  const st = {
    taken_at: $("p-taken").value || null,
    exposure_time: parseShutter($("p-shutter").value),
    f_number: num("p-fnum"), iso: num("p-iso"), focal_length: num("p-focal"), focal_length_35mm: num("p-focal35"),
    exposure_bias: num("p-bias"),
    flash: $("p-flash").value === "" ? null : $("p-flash").value === "true",
    white_balance: $("p-wb").value || null,
  };
  if (st.taken_at) st.taken_at = st.taken_at.slice(0, 16);
  for (const k of ["iso", "focal_length_35mm"]) if (st[k] != null) st[k] = Math.round(st[k]);
  const badField = Object.entries(st).find(([, v]) => typeof v === "number" && !Number.isFinite(v));
  if (badField) throw new Error(badField[0] === "exposure_time" ? "셔터 속도는 1/250이나 2처럼 적어 주세요." : "촬영 설정에는 숫자만 적어 주세요.");
  return st;
}

$("photo-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const msg = $("photo-msg");
  const kind = checked("pkind");
  if (!photoData) return say(msg, "올릴 사진을 먼저 골라 주세요.", "error");
  if (!kind) return say(msg, "무엇을 찍었는지 골라 주세요.", "error");
  let settings;
  try { settings = readSettings(); } catch (err) { return say(msg, err.message, "error"); }
  const btn = e.submitter; if (btn) btn.disabled = true;
  say(msg, "올리는 중…");
  try {
    await api("/api/learn/photos", { kind, caption: $("p-caption").value, settings, image: photoData.slice(photoData.indexOf(",") + 1) });
    say(msg, "사진을 올렸어요. 아래 '우리 모둠 사진'에서 볼 수 있어요.", "ok");
    $("photo-form").reset();
    photoData = null;
    $("p-preview").hidden = true;
    $("p-tip").textContent = "";
    loadPhotos();
  } catch (err) {
    if (err.status === 401) return showJoin();
    say(msg, err.status === 413 ? "사진이 너무 커요. 다른 사진을 골라 주세요." : err.message, "error");
  } finally {
    if (btn) btn.disabled = false;
  }
});

async function loadPhotos() {
  const box = $("photos");
  try {
    const { photos } = await api("/api/learn/photos");
    box.replaceChildren(...(photos.length
      ? photos.map((p) => photoCard(p, `/api/learn/photos/${p.id}/image`, p.student_no ? `${p.student_no}번` : ""))
      : [el("p", { class: "muted", text: "아직 올린 사진이 없어요." })]));
  } catch (err) {
    if (err.status === 401) return showJoin();
    box.replaceChildren(el("p", { class: "msg error", text: err.message }));
  }
}

start();
