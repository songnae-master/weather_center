"use strict";
// 교사 화면: 로그인·비밀번호 변경, 수업(수업코드·제출물·CSV), 월간 리포트 편집, 장비 점검, 계정 관리(관리자).
// common.js, icons.js 다음에 읽는다. 사용자 입력은 언제나 textContent로만 출력한다.

let me = null;
const panel = () => $("panel");
const views = ["login-view", "pw-view", "app-view"];
function show(id) { for (const v of views) $(v).hidden = v !== id; }

/* ---------- 로그인 ---------- */
async function init() {
  try {
    me = await api("/api/auth/me");
  } catch {
    show("login-view");
    return $("login-email").focus();
  }
  $("who").textContent = `${me.name} 선생님${me.admin ? " (관리자)" : ""}`;
  if (me.must_change_pw) return openPassword(true);
  show("app-view");
  $("tab-admin").hidden = !me.admin;
  route();
}

$("login-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    await api("/api/auth/login", { email: $("login-email").value, password: $("login-pw").value });
    $("login-pw").value = "";
    say($("login-msg"), "");
    init();
  } catch (err) {
    say($("login-msg"), err.message, "error");
  }
});

function openPassword(forced) {
  show("pw-view");
  $("pw-lead").textContent = forced ? "임시 비밀번호로 들어왔어요. 계속하려면 새 비밀번호를 정해 주세요." : "바꾸면 다른 기기의 로그인은 모두 끊겨요.";
  $("pw-cancel").hidden = forced;
  $("pw-current").focus();
}
$("pw-open").addEventListener("click", () => openPassword(false));
$("pw-cancel").addEventListener("click", () => { say($("pw-msg"), ""); init(); });
$("pw-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const [cur, n1, n2] = [$("pw-current").value, $("pw-new").value, $("pw-new2").value];
  if (n1 !== n2) return say($("pw-msg"), "새 비밀번호 두 칸이 서로 달라요.", "error");
  if (n1.length < 10) return say($("pw-msg"), "새 비밀번호는 10자 이상이어야 해요.", "error");
  try {
    await api("/api/auth/password", { current: cur, new: n1 });
    for (const id of ["pw-current", "pw-new", "pw-new2"]) $(id).value = "";
    say($("pw-msg"), "");
    init();
  } catch (err) {
    say($("pw-msg"), err.message, "error");
  }
});
$("logout-btn").addEventListener("click", async () => {
  await api("/api/auth/logout", {}).catch(() => {});
  location.hash = "";
  init();
});

/* ---------- 화면 전환 (#classes, #class/ID, #reports, #reports/2026-12, #equipment, #admin) ---------- */
window.addEventListener("hashchange", () => me && !me.must_change_pw && route());
function route() {
  const [name, arg] = (location.hash.slice(1) || "classes").split("/");
  const tab = name === "class" ? "classes" : name;
  document.querySelectorAll("#tabs a").forEach((a) => a.toggleAttribute("aria-current", a.getAttribute("href") === "#" + tab));
  document.querySelectorAll("#tabs a[aria-current]").forEach((a) => a.setAttribute("aria-current", "page"));
  const pages = { classes: classesPage, class: classPage, reports: reportsPage, equipment: equipmentPage, admin: adminPage };
  (pages[name] || classesPage)(arg).catch(handleError);
}
function handleError(err) {
  if (err.status === 401) { me = null; return init(); }
  if (err.code === "must_change_pw") return openPassword(true);
  panel().replaceChildren(el("p", { class: "msg error", text: err.message }));
}
const confirmAsk = (text) => window.confirm(text);
const table = (head, rows) => el("div", { class: "table-wrap" },
  el("table", { class: "data-table" }, el("thead", {}, el("tr", {}, ...head.map((h) => el("th", { text: h })))), el("tbody", {}, ...rows)));
const KIND = { freesem: "자유학기", club: "동아리" };

/* ---------- 수업 목록 ---------- */
async function classesPage() {
  const { classes } = await api("/api/teacher/classes");
  const msg = el("p", { class: "msg", hidden: true, role: "status" });
  const title = el("input", { type: "text", maxlength: 60, required: true, placeholder: "예: 1학년 자유학기 꼬마 기상관측소 A반" });
  const kind = el("select", {}, el("option", { value: "freesem", text: "자유학기 주제선택" }), el("option", { value: "club", text: "기상 동아리" }));
  const form = el("form", { class: "card form", novalidate: true },
    el("div", { class: "row" },
      el("label", { class: "field" }, el("span", { text: "새 수업 이름" }), title),
      el("label", { class: "field" }, el("span", { text: "종류" }), kind),
      el("button", { class: "btn", type: "submit", text: "수업 만들기" })),
    el("p", { class: "hint", text: "수업을 만들면 학생이 들어올 8자리 수업코드가 생겨요. 수업은 학년도 말(2월 말)에 자동으로 닫히고, 보존 기간이 지나면 제출물과 함께 지워져요." }),
    msg);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const r = await api("/api/teacher/classes", { title: title.value, kind: kind.value });
      location.hash = "#class/" + r.id;
    } catch (err) { say(msg, err.message, "error"); }
  });
  const rows = classes.map((c) => el("tr", {},
    el("td", {}, el("a", { href: "#class/" + c.id, text: c.title })),
    el("td", { text: KIND[c.kind] }),
    el("td", { text: c.active ? c.join_code : "—" }),
    el("td", { text: c.active ? "열림" : "닫힘" }),
    el("td", { text: c.submissions }),
    el("td", { text: c.photos }),
    me.admin ? el("td", { text: c.owner }) : null));
  panel().replaceChildren(
    el("h2", { text: "수업" }), form,
    el("h2", { text: "내 수업" }),
    classes.length ? table(["수업", "종류", "수업코드", "상태", "일지", "사진", ...(me.admin ? ["담당"] : [])], rows) : el("p", { class: "muted", text: "아직 만든 수업이 없어요." }));
}

/* ---------- 수업 상세 ---------- */
function scoreText(sc) {
  if (!sc || sc.status === "pending") return "채점 전";
  if (sc.status === "no_data") return "자료 부족";
  return `기온 ${sc.temp_hit ? "O" : "X"}(${fmt(sc.actual_max)}°C) · 비 ${sc.rain_hit ? "O" : "X"}(${fmt(sc.actual_precip)}mm)`;
}

async function classPage(id) {
  const [{ class: c, submissions, groups }, { photos }] = await Promise.all([
    api("/api/teacher/classes/" + encodeURIComponent(id)),
    api(`/api/teacher/classes/${encodeURIComponent(id)}/photos`),
  ]);
  const msg = el("p", { class: "msg", hidden: true, role: "status" });
  const toggle = el("button", { class: "btn quiet", type: "button", text: c.active ? "수업 닫기" : "다시 열기(새 코드)" });
  toggle.addEventListener("click", async () => {
    if (c.active && !confirmAsk("수업을 닫으면 지금 들어와 있는 학생이 모두 나가지고 수업코드를 더 쓸 수 없어요. 닫을까요?")) return;
    try { await api(`/api/teacher/classes/${c.id}/active`, { active: !c.active }); route(); } catch (err) { say(msg, err.message, "error"); }
  });
  const wipe = el("button", { class: "btn danger", type: "button", text: "제출물 모두 지우기" });
  wipe.addEventListener("click", async () => {
    if (!confirmAsk(`'${c.title}'의 일지 ${submissions.length}건과 사진 ${photos.length}장을 모두 지웁니다. 되돌릴 수 없어요. 지울까요?`)) return;
    try { await api(`/api/teacher/classes/${c.id}/delete-data`, {}); route(); } catch (err) { say(msg, err.message, "error"); }
  });
  const csv = el("a", { class: "btn quiet", href: `/api/teacher/classes/${c.id}/export`, download: `class-${c.id}-journal.csv`, text: "CSV 내려받기" });

  const groupRows = groups.map((g) => el("tr", {},
    el("td", { text: `${g.group_no}모둠` }), el("td", { text: g.scored }),
    el("td", { text: g.scored ? `${g.temp_hits} (${Math.round((g.temp_hits / g.scored) * 100)}%)` : "—" }),
    el("td", { text: g.scored ? `${g.rain_hits} (${Math.round((g.rain_hits / g.scored) * 100)}%)` : "—" })));

  const subRows = submissions.map((s) => {
    const j = s.journal;
    const del = el("button", { class: "btn danger small", type: "button", text: "지우기" });
    del.addEventListener("click", async () => {
      if (!confirmAsk("이 일지를 지울까요?")) return;
      try { await api(`/api/teacher/submissions/${s.id}/delete`, {}); route(); } catch (err) { say(msg, err.message, "error"); }
    });
    return el("tr", {},
      el("td", { text: mdh(s.created_at) }),
      el("td", { text: `${s.group_no}모둠${s.student_no ? ` ${s.student_no}번` : ""}` }),
      el("td", { text: dateLabel(j.date) }),
      el("td", { text: `${SKY_LABEL[j.sky]} / ${CLOUD_LABEL[j.cloud]}${j.cloud_note ? ` (${j.cloud_note})` : ""}` }),
      el("td", { text: j.observation }),
      el("td", { text: `${SKY_LABEL[j.forecast.weather]}, ${fmt(j.forecast.max_temp)}°C` }),
      el("td", { text: scoreText(s.score) }),
      el("td", {}, del));
  });

  const photoCards = photos.map((p) => {
    const del = el("button", { class: "btn danger small", type: "button", text: "사진 지우기" });
    del.addEventListener("click", async () => {
      if (!confirmAsk("이 사진을 지울까요?")) return;
      try { await api(`/api/teacher/photos/${p.id}/delete`, {}); route(); } catch (err) { say(msg, err.message, "error"); }
    });
    return photoCard(p, `/api/teacher/photos/${p.id}/image`, `${p.group_no}모둠${p.student_no ? ` ${p.student_no}번` : ""}`, el("div", { class: "actions" }, del));
  });

  panel().replaceChildren(
    el("p", {}, el("a", { href: "#classes", text: "← 수업 목록" })),
    el("h2", { text: c.title }),
    el("div", { class: "grid2" },
      el("div", { class: "card stack" },
        el("div", { class: "tile-label", text: c.active ? "수업코드 (학생은 배움터 /learn 에서 입력)" : "닫힌 수업" }),
        c.active ? el("div", { class: "code", text: c.join_code }) : el("p", { class: "muted", text: "다시 열면 새 수업코드가 생겨요." }),
        el("p", { class: "hint", text: `${KIND[c.kind]} · ${timeOf(c.expires_at, { year: "numeric", month: "long", day: "numeric" })}에 자동으로 닫혀요.` }),
        el("div", { class: "actions" }, toggle, csv, wipe), msg),
      el("div", { class: "card stack" },
        el("div", { class: "tile-label", text: "진로탐색 카드" }),
        el("p", { text: "예보 맞히기를 마친 뒤 기상·기후 분야 직업을 함께 살펴보세요." }),
        el("ul", {}, ...[
          "예보관: 관측값과 일기도로 날씨를 예측하고 알려요.",
          "기상 관측 기술자: 관측 장비를 설치·점검하고 자료 품질을 관리해요.",
          "기후변화 연구원: 오랜 기간의 자료로 기후 변화를 분석해요.",
          "항공·해양 기상 전문가: 비행기와 배의 안전을 위한 날씨 정보를 만들어요.",
          "데이터 과학자: 많은 관측 자료에서 규칙을 찾고 예측 모델을 만들어요.",
        ].map((t) => el("li", { text: t }))))),
    el("h2", { text: "모둠별 예보 정확도" }),
    el("p", { class: "lead", text: "최고기온은 실제와 ±2°C 안, 비는 0.5mm 기준으로 채점해요. 다음 날이 지나야 채점돼요." }),
    groups.length ? table(["모둠", "채점된 예보", "기온 맞힘", "비 맞힘"], groupRows) : el("p", { class: "muted", text: "아직 제출된 일지가 없어요." }),
    el("h2", { text: `제출된 일지 (${submissions.length}건)` }),
    submissions.length ? table(["제출", "모둠", "관측일", "하늘 / 구름", "관찰", "예보", "채점", ""], subRows) : el("p", { class: "muted", text: "학생이 배움터에서 수업코드로 들어와 일지를 내면 여기에 보여요." }),
    el("h2", { text: `하늘 사진 (${photos.length}장)` }),
    el("p", { class: "lead", text: "사진은 위치·기종 같은 메타데이터를 지우고 촬영 설정만 저장해요. 얼굴이나 개인정보가 보이는 사진은 지워 주세요." }),
    photos.length ? el("div", { class: "photo-grid" }, ...photoCards) : el("p", { class: "muted", text: "학생이 배움터에서 사진을 올리면 여기에 보여요." }));
}

/* ---------- 월간 리포트 ---------- */
const STATUS_LABEL = { none: "작성 전", draft: "초안", published: "게시됨" };
async function reportsPage(month) {
  const { months } = await api("/api/teacher/reports");
  month = month || months[0]?.month;
  const list = el("ul", { class: "month-list" }, ...months.map((m) => el("li", {},
    el("a", { href: "#reports/" + m.month, "aria-current": m.month === month ? "page" : null, text: `${m.month} · ${STATUS_LABEL[m.status]}` }))));
  if (!month) return panel().replaceChildren(el("h2", { text: "월간 리포트" }), el("p", { class: "muted", text: "아직 리포트를 만들 수 있는 달이 없어요." }));
  const r = await api("/api/teacher/reports/" + encodeURIComponent(month));
  const S = r.stats;
  const comment = el("textarea", { maxlength: 2000, placeholder: "기상 동아리·담당 교사의 한마디, 이달 날씨에 얽힌 학교 행사 이야기 등을 적어 주세요." });
  comment.value = r.comment;
  const msg = el("p", { class: "msg", hidden: true, role: "status" });
  const save = async (status) => {
    try {
      await api("/api/teacher/reports/" + encodeURIComponent(month), { comment: comment.value, status });
      say(msg, status === "published" ? "게시했어요. 기상 리포트 페이지에서 누구나 볼 수 있어요." : "초안으로 저장했어요(공개되지 않아요).", "ok");
      reportsPage(month).catch(handleError);
    } catch (err) { say(msg, err.message, "error"); }
  };
  const btnDraft = el("button", { class: "btn quiet", type: "button", text: r.status === "published" ? "게시 내리고 초안으로" : "초안 저장" });
  btnDraft.addEventListener("click", () => save("draft"));
  const btnPub = el("button", { class: "btn", type: "button", text: r.status === "published" ? "고친 내용 게시" : "게시하기" });
  btnPub.addEventListener("click", () => save("published"));
  panel().replaceChildren(
    el("h2", { text: "월간 리포트" }),
    el("p", { class: "lead", text: "통계와 문장 초안은 관측 자료로 자동으로 만들어져요. 교사 코멘트를 더해 게시하면 '기상 리포트' 페이지에 공개돼요." }),
    list,
    el("h2", { text: `${month} (${STATUS_LABEL[r.status]})` }),
    r.complete ? null : el("p", { class: "msg", text: "아직 끝나지 않은 달이에요. 지금까지의 자료로 계산했어요." }),
    el("div", { class: "card stack" },
      el("div", { class: "tile-label", text: "자동 초안" }),
      el("ul", { class: "report-lines" }, ...r.draft.map((t) => el("li", { text: t }))),
      el("p", { class: "hint", text: `자료가 있는 날 ${S.days_with_data}일 · 관측 비율 ${fmt(S.coverage, 0)}%` })),
    el("div", { class: "card stack" },
      el("label", { class: "field" }, el("span", { text: "교사 코멘트 (2000자까지)" }), comment),
      me.admin
        ? el("div", { class: "actions" }, btnDraft, btnPub, r.status === "published" ? el("a", { href: "/reports/?m=" + month, text: "공개 페이지 보기" }) : null)
        : r.status === "published"
          ? el("p", { class: "hint", text: "게시된 리포트는 관리자만 고칠 수 있어요." })
          : el("div", { class: "actions" }, btnDraft, el("span", { class: "hint", text: "게시는 관리자가 해요. 초안을 저장한 뒤 관리자에게 알려 주세요." })),
      msg));
}

/* ---------- 장비 점검 ---------- */
const CHECK_ITEMS = [
  ["battery", "배터리·태양광 패널", "배터리 %와 패널 먼지를 확인"],
  ["rain_gauge", "강수 센서", "깔때기에 낙엽·흙이 막혔는지"],
  ["level", "수평", "윗면 기포 수준기가 가운데인지"],
  ["cleanliness", "센서 오염", "새 배설물·거미줄·눈"],
];
const CHECK_STATE = { ok: "이상 없음", issue: "문제 있음", fixed: "고침" };
async function equipmentPage() {
  const [{ checks }, dash] = await Promise.all([api("/api/teacher/equipment"), api("/api/dashboard").catch(() => null)]);
  const D = dash?.device || {};
  const date = el("input", { type: "date", value: kstDate(), max: kstDate() });
  const selects = Object.fromEntries(CHECK_ITEMS.map(([k]) => [k, el("select", {}, ...Object.entries(CHECK_STATE).map(([v, t]) => el("option", { value: v, text: t })))]));
  const memo = el("textarea", { maxlength: 500, placeholder: "점검한 학생 모둠, 고친 내용, 다음에 할 일" });
  const msg = el("p", { class: "msg", hidden: true, role: "status" });
  const form = el("form", { class: "card form", novalidate: true },
    el("label", { class: "field" }, el("span", { text: "점검일" }), date),
    el("p", { class: "hint", text: `관측기가 보낸 최근 값: 배터리 ${D.battery_pct == null ? "—" : fmt(D.battery_pct, 0) + "%"}, 기울기 ${D.tilt == null ? "—" : fmt(D.tilt) + "°"} (2°보다 크면 수평을 다시 맞춰요)` }),
    el("div", { class: "row" }, ...CHECK_ITEMS.map(([k, label, hint]) =>
      el("label", { class: "field" }, el("span", {}, label, " ", el("small", { text: hint })), selects[k]))),
    el("label", { class: "field" }, el("span", { text: "메모 (500자까지)" }), memo),
    el("div", { class: "actions" }, el("button", { class: "btn", type: "submit", text: "점검 기록 저장" })), msg);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      await api("/api/teacher/equipment", {
        checked_on: date.value, memo: memo.value,
        items: Object.fromEntries(CHECK_ITEMS.map(([k]) => [k, selects[k].value])),
      });
      equipmentPage().catch(handleError);
    } catch (err) { say(msg, err.message, "error"); }
  });
  const rows = checks.map((c) => el("tr", {},
    el("td", { text: c.checked_on }),
    ...CHECK_ITEMS.map(([k]) => el("td", { text: CHECK_STATE[c.items[k]] || "—" })),
    el("td", { text: c.memo }), el("td", { text: c.by || "—" })));
  panel().replaceChildren(
    el("h2", { text: "장비 점검" }),
    el("p", { class: "lead", text: "기상 동아리가 석 달마다 관측기를 점검해요. 마지막 점검일은 대시보드의 '관측기 상태'에 보여요." }),
    form,
    el("h2", { text: "점검 기록" }),
    checks.length ? table(["점검일", ...CHECK_ITEMS.map(([, l]) => l), "메모", "기록한 교사"], rows) : el("p", { class: "muted", text: "아직 점검 기록이 없어요." }));
}

/* ---------- 계정 관리(관리자) ---------- */
async function adminPage() {
  if (!me.admin) return classesPage();
  const [{ teachers }, { entries }] = await Promise.all([api("/api/admin/teachers"), api("/api/admin/audit")]);
  const msg = el("p", { class: "msg", hidden: true, role: "status" });
  const secret = el("div", { hidden: true, class: "card stack" });
  const showSecret = (who, pw) => {
    secret.hidden = false;
    secret.replaceChildren(
      el("div", { class: "tile-label", text: `${who}의 임시 비밀번호 (지금 한 번만 보여요)` }),
      el("div", { class: "secret", text: pw }),
      el("p", { class: "hint", text: "직접 전달해 주세요. 72시간 안에 처음 로그인해서 새 비밀번호로 바꿔야 해요." }));
  };
  const email = el("input", { type: "email", required: true, placeholder: "teacher@ggm.goe.go.kr" });
  const name = el("input", { type: "text", maxlength: 30, required: true, placeholder: "이름" });
  const form = el("form", { class: "card form", novalidate: true },
    el("div", { class: "row" },
      el("label", { class: "field" }, el("span", { text: "이메일" }), email),
      el("label", { class: "field" }, el("span", { text: "이름" }), name),
      el("button", { class: "btn", type: "submit", text: "교사 추가" })), msg);
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      const r = await api("/api/admin/teachers", { email: email.value, name: name.value });
      await adminPage();
      showSecretAfter(r.email, r.temp_password);
    } catch (err) { say(msg, err.message, "error"); }
  });
  const rows = teachers.map((t) => {
    const self = t.email === me.email;
    const reset = el("button", { class: "btn quiet small", type: "button", text: "임시 비밀번호 재발급", disabled: self || null });
    reset.addEventListener("click", async () => {
      if (!confirmAsk(`${t.email}의 비밀번호를 새 임시 비밀번호로 바꿀까요? 지금 로그인은 끊겨요.`)) return;
      try { const r = await api(`/api/admin/teachers/${t.id}/reset`, {}); await adminPage(); showSecretAfter(t.email, r.temp_password); } catch (err) { say(msg, err.message, "error"); }
    });
    const dis = el("button", { class: t.disabled ? "btn quiet small" : "btn danger small", type: "button", text: t.disabled ? "다시 쓰기" : "비활성화", disabled: self || null });
    dis.addEventListener("click", async () => {
      if (!t.disabled && !confirmAsk(`${t.email} 계정을 비활성화할까요? 로그인할 수 없게 돼요.`)) return;
      try { await api(`/api/admin/teachers/${t.id}/disabled`, { disabled: !t.disabled }); adminPage().catch(handleError); } catch (err) { say(msg, err.message, "error"); }
    });
    return el("tr", {},
      el("td", { text: t.name }), el("td", { text: t.email }), el("td", { text: t.admin ? "관리자" : "교사" }),
      el("td", { text: t.disabled ? "비활성" : t.pending ? "첫 로그인 전" : "사용 중" }),
      el("td", {}, el("div", { class: "actions" }, reset, dis)));
  });
  const audit = entries.map((a) => el("tr", {}, el("td", { text: mdh(a.at) }), el("td", { text: a.who || "—" }), el("td", { text: a.action }), el("td", { text: a.target })));
  panel().replaceChildren(
    el("h2", { text: "계정 관리" }),
    el("p", { class: "lead", text: "교사를 추가하면 임시 비밀번호가 한 번 보여요. 학생 계정은 따로 없고, 수업코드로 들어와요." }),
    form, secret,
    el("h2", { text: "교사 계정" }), table(["이름", "이메일", "역할", "상태", ""], rows),
    el("h2", { text: "최근 기록 (200건)" }), table(["시각", "누가", "무엇을", "대상"], audit));
  showSecretAfter = showSecret;
}
let showSecretAfter = () => {};

init();
