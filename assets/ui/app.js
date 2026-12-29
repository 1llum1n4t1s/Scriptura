"use strict";
// Scriptura 管理画面の少量の JS（CSP で同一オリジンのファイルだけを許可。インライン script は使わない）。
// 役割は文字数カウンター・選択欄とチェックボックスの自動送信・「アプリ」画面の「アプリの更新」パネルの操作・ホームの「次にやること」への診断の失敗の追加・「実行中」パネルと実行状況の自動更新・ページ遷移の View Transitions の名前付けだけ。送信内容の検査はすべてサーバー側で行う（ここでの表示は目安）。
// 単位の文言は表示言語に合わせてサーバーが body の data 属性に入れる（CSP のためインライン script は使わない）。
(() => {
  const encoder = new TextEncoder();
  // 改行は保存時に LF へ揃えるので、数えるときも CRLF を 1 文字として扱う。
  const normalize = text => text.replace(/\r\n?/g, "\n");
  const pad = n => String(n).padStart(2, "0");
  // サーバーの `views::clock` と同じ形（1 時間以上は H:MM:SS、未満は M:SS）。
  const clock = total => {
    const s = Math.max(0, Math.floor(total));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    return h > 0 ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
  };
  const units = () => ({
    chars: document.body.dataset.unitChars || "",
    bytes: document.body.dataset.unitBytes || "",
  });
  const update = (area, counter) => {
    const text = normalize(area.value);
    const maxChars = Number(area.dataset.max || 0);
    const maxBytes = Number(area.dataset.maxBytes || 0);
    if (maxChars) {
      const count = [...text].length;
      counter.textContent = `${count} / ${maxChars} ${units().chars}`;
      counter.classList.toggle("over", count > maxChars);
    } else if (maxBytes) {
      const bytes = encoder.encode(text).length;
      counter.textContent = `${bytes} / ${maxBytes} ${units().bytes}`;
      counter.classList.toggle("over", bytes > maxBytes);
    }
  };
  document.addEventListener("DOMContentLoaded", () => {
    for (const counter of document.querySelectorAll(".counter[data-for]")) {
      // 欄は別のフォームに属すことも、同じ name が複数あることもあるので、id で結び付ける。
      const area = document.getElementById(counter.dataset.for);
      if (!(area instanceof HTMLTextAreaElement)) continue;
      area.addEventListener("input", () => update(area, counter));
      update(area, counter);
    }
    // 更新の設定のチェックボックスと履歴の絞り込みは、変えた時点で送信する（JS が無い環境ではボタンで送る）。
    for (const control of document.querySelectorAll("[data-autosubmit]")) {
      const form = control.closest("form");
      const fallback = form && form.querySelector("[data-autosubmit-fallback]");
      if (fallback) fallback.hidden = true;
      control.addEventListener("change", () => form && form.submit());
    }
    const panel = document.querySelector("[data-updates]");
    if (panel) setupUpdates(panel);
    const activity = document.querySelector("[data-activity]");
    if (activity) setupActivity(activity);
    const next = document.querySelector("[data-doctor-check]");
    if (next) checkDoctor(next);
    const job = document.querySelector("[data-job]");
    if (job) setupJob(job);
  });

  // ページ間の View Transitions（CSS の `@view-transition` が有効にする）。名前は同じページで 1 つの要素にだけ付ける:
  // 離れるページでは直前に押した `[data-vt]` の要素（リンク、またはフォームのボタン）、着いたページでは同じ値の
  // `[data-vt-target]`。付けるのは遷移の間だけ。未対応のブラウザー・動きを減らす設定では何もしない。
  const reduceMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  let vtTrigger = null;
  document.addEventListener("click", event => {
    const origin = event.target instanceof Element ? event.target.closest("a[data-vt], form[data-vt] button") : null;
    vtTrigger = origin;
  }, true);
  const VT_KEY = "scriptura-vt";
  window.addEventListener("pageswap", event => {
    const trigger = vtTrigger;
    vtTrigger = null;
    try { sessionStorage.removeItem(VT_KEY); } catch (_) { /* 保存できなくても遷移は普通に進む */ }
    if (!event.viewTransition || reduceMotion() || !trigger || !trigger.isConnected) return;
    if (event.activation && event.activation.navigationType !== "push") return;
    const holder = trigger.closest("[data-vt]");
    if (!holder) return;
    trigger.style.viewTransitionName = holder.dataset.vt;
    try { sessionStorage.setItem(VT_KEY, holder.dataset.vt); } catch (_) { /* 同上 */ }
  });
  // bfcache から戻ったとき、離れる直前に付けた名前が残らないようにする。
  window.addEventListener("pageshow", event => {
    if (!event.persisted) return;
    for (const el of document.querySelectorAll("[data-vt], [data-vt] button, a[data-vt]")) el.style.viewTransitionName = "";
  });
  window.addEventListener("pagereveal", event => {
    let name = null;
    try { name = sessionStorage.getItem(VT_KEY); sessionStorage.removeItem(VT_KEY); } catch (_) { /* 同上 */ }
    if (!name || !event.viewTransition || reduceMotion()) return;
    const target = Array.from(document.querySelectorAll("[data-vt-target]")).find(el => el.dataset.vtTarget === name);
    if (!target) return;
    target.style.viewTransitionName = name;
    event.viewTransition.finished.finally(() => { target.style.viewTransitionName = ""; });
  });

  // ホームの「次にやること」に診断の失敗を足す。診断は外部のプロセスを起動して時間がかかるので、ホームの表示は
  // 待たせず、開いた後に 1 回だけ GET /doctor（診断の画面と同じ結果）を取る。結果が出るまでは「対応なし」と言わない。
  async function checkDoctor(panel) {
    const none = panel.querySelector("[data-next-none]");
    const noneText = none ? none.textContent : "";
    // 読み上げは、最初から空で置いてある status にだけ出す（失敗と「確認できない」のときだけ）。
    const status = panel.querySelector("[data-next-status]");
    const announce = message => { if (status) status.textContent = message; };
    if (none) none.textContent = panel.dataset.checking;
    let ok = null;
    try {
      const response = await fetch("/doctor", {
        cache: "no-store",
        credentials: "same-origin",
        headers: { "Accept": "text/html" },
        signal: AbortSignal.timeout(45000),
      });
      if (!response.ok) throw new Error(String(response.status));
      const doc = new DOMParser().parseFromString(await response.text(), "text/html");
      const result = doc.querySelector("[data-doctor-ok]");
      if (result) ok = result.dataset.doctorOk === "true";
    } catch (_) { /* 確認できなかったものとして示す */ }
    if (ok === true) {
      if (none) none.textContent = noneText;
      return;
    }
    if (ok === null) {
      announce(panel.dataset.unknown);
      if (none) { none.textContent = panel.dataset.unknown; return; }
      const note = document.createElement("p");
      note.className = "note";
      note.textContent = panel.dataset.unknown;
      panel.querySelector(".next-list").after(note);
      return;
    }
    announce(panel.dataset.failed);
    const link = document.createElement("a");
    link.href = "/doctor";
    link.textContent = panel.dataset.failed;
    const item = document.createElement("li");
    item.append(link);
    let list = panel.querySelector(".next-list");
    if (!list) {
      list = document.createElement("ol");
      list.className = "next-list";
      none.after(list);
      none.remove();
    }
    list.prepend(item);
  }

  // ホームの「実行中」パネル。2 秒ごとに GET /activity（サーバーが作る HTML の断片）を取り、パネルの中身だけを置き換える。
  // 経過・残りの秒は取得の間も 1 秒ごとにここで進める（サーバー時刻との差を補正）。JS が無い環境では、開いた時点の表示のまま。
  function setupActivity(panel) {
    const POLL_MS = 2000;
    const text = name => panel.dataset[name] || "";
    const note = panel.querySelector("[data-activity-stale]");
    const body = () => panel.querySelector("[data-activity-body]");
    let skew = 0; // サーバー時刻 - ブラウザー時刻（ミリ秒）
    let inflight = false;
    const tick = () => {
      const now = Math.floor((Date.now() + skew) / 1000);
      for (const el of panel.querySelectorAll("[data-since]")) {
        const next = clock(now - Number(el.dataset.since));
        if (el.textContent !== next) el.textContent = next;
      }
      for (const el of panel.querySelectorAll("[data-until]")) {
        const next = clock(Number(el.dataset.until) - now);
        if (el.textContent !== next) el.textContent = next;
      }
    };
    // 秒だけが違う断片を「同じ」とみなすための比較用の文字列。
    const signature = element => {
      const copy = element.cloneNode(true);
      copy.removeAttribute("data-now");
      copy.removeAttribute("data-runs-latest");
      for (const el of copy.querySelectorAll("[data-since],[data-until]")) el.textContent = "";
      return copy.outerHTML;
    };
    // フォーカスやテキスト選択がパネルの中にあるあいだは、置き換えを次の回へ延ばす。
    const holding = element => {
      const active = document.activeElement;
      if (active && active !== document.body && element.contains(active)) return true;
      const selection = document.getSelection();
      return !!selection && !selection.isCollapsed &&
        (element.contains(selection.anchorNode) || element.contains(selection.focusNode));
    };
    const showNote = message => {
      if (!note) return;
      note.textContent = message || "";
      note.hidden = !message;
    };
    // 置き換えを延ばす最大の回数（2 秒おきなので約 10 秒）。超えたら、選択やフォーカスがあっても置き換える。
    const MAX_HOLDS = 5;
    let bodyHolds = 0;
    let runsHolds = 0;
    let held = false; // 保守の部分の置き換えを延ばしている間は、古い行の経過を進めない。
    // 「最近の保守」を取り直す必要があるか。成功して反映するまで覚える。
    let runsPending = false;
    const latestOf = element => (element && element.dataset.runsLatest) || "";
    const initialBody = body();
    let reflectedLatest = latestOf(initialBody);
    // 置き換えたとき、フォーカスしていたリンクと同じ href があれば、フォーカスを戻す。
    const replaceKeepingFocus = (current, next) => {
      const active = document.activeElement;
      const href = active && active !== document.body && current.contains(active) && active.tagName === "A"
        ? active.getAttribute("href") : null;
      const imported = document.importNode(next, true);
      current.replaceWith(imported);
      if (href === null) return;
      for (const link of imported.querySelectorAll("a[href]")) {
        if (link.getAttribute("href") === href) { link.focus(); break; }
      }
    };
    // 保守の部分を反映する。
    const applyBody = doc => {
      const next = doc.querySelector("[data-activity-body]");
      if (!next) throw new Error("fragment");
      const current = body();
      if (!current) return;
      if (Number(next.dataset.count) < Number(current.dataset.count)) runsPending = true;
      if (latestOf(next) !== reflectedLatest) runsPending = true;
      if (signature(next) === signature(current)) {
        skew = Number(next.dataset.now) * 1000 - Date.now();
        bodyHolds = 0; held = false; tick();
        return;
      }
      if (holding(current) && bodyHolds < MAX_HOLDS) { bodyHolds += 1; held = true; return; }
      bodyHolds = 0; held = false;
      skew = Number(next.dataset.now) * 1000 - Date.now();
      replaceKeepingFocus(current, next);
      tick();
    };
    // 「最近の保守」を反映できたら true。延ばしたときは false（次の回で再試行する）。
    const applyRuns = doc => {
      const next = doc.querySelector("[data-activity-runs]");
      const current = document.querySelector("[data-activity-runs]");
      if (!next || !current) throw new Error("fragment");
      const latest = latestOf(doc.querySelector("[data-activity-body]"));
      if (next.outerHTML !== current.outerHTML) {
        if (holding(current) && runsHolds < MAX_HOLDS) { runsHolds += 1; return false; }
        replaceKeepingFocus(current, next);
      }
      runsHolds = 0;
      reflectedLatest = latest;
      return true;
    };
    const load = async withRuns => {
      const response = await fetch(withRuns ? "/activity?runs=1" : "/activity", {
        cache: "no-store",
        credentials: "same-origin",
        headers: { "Accept": "text/html" },
        signal: AbortSignal.timeout(10000),
      });
      if (response.status === 401) { const error = new Error("401"); error.unauthorized = true; throw error; }
      if (!response.ok) throw new Error(String(response.status));
      return new DOMParser().parseFromString(await response.text(), "text/html");
    };
    // 画面の入力が、読み込み時の値から変わっているフォームがあるか（再読み込みで入力を失わないための判定）。
    const formsChanged = () => {
      for (const field of document.querySelectorAll("form input, form textarea, form select")) {
        if (field.type === "hidden") continue;
        if (field.tagName === "SELECT") {
          if (Array.from(field.options).some(option => option.selected !== option.defaultSelected)) return true;
        } else if (field.type === "checkbox" || field.type === "radio") {
          if (field.checked !== field.defaultChecked) return true;
        } else if (field.value !== field.defaultValue) {
          return true;
        }
      }
      return false;
    };
    let wasUnauthorized = false; // 401 を見た後、まだ成功していない。
    let reloadNeeded = false; // 再読み込みしたいが、入力中のフォームがあるため注記だけを残している。
    const poll = async () => {
      if (inflight || document.hidden) return;
      inflight = true;
      try {
        applyBody(await load(false));
        if (runsPending && applyRuns(await load(true))) runsPending = false;
        if (wasUnauthorized) {
          // ログインが戻った。埋め込まれている CSRF トークンが古い可能性があるので、再読み込みする。
          // 入力中のフォームがあるときは、入力を失わないよう再読み込みせず、注記だけを残す。
          wasUnauthorized = false;
          if (formsChanged()) reloadNeeded = true; else { location.reload(); return; }
        }
        showNote(reloadNeeded ? text("reload") : "");
      } catch (error) {
        // 401 でも止めない（常駐の再起動の直後・別タブでのログインの後に、次の周期で復帰できるように）。
        if (error && error.unauthorized) wasUnauthorized = true;
        showNote(error && error.unauthorized ? text("expired") : text("stale"));
      } finally {
        inflight = false;
      }
    };
    if (initialBody) skew = Number(initialBody.dataset.now) * 1000 - Date.now();
    tick();
    setInterval(() => { if (!document.hidden && !held) tick(); }, 1000);
    setInterval(poll, POLL_MS);
    document.addEventListener("visibilitychange", () => { if (!document.hidden) { tick(); poll(); } });
  }

  // 実行状況（/jobs/{id}）。実行中だけ 2 秒ごとに GET /jobs/{id}/status（サーバーが作る HTML の断片）を取り、
  // 段階の部分だけを置き換える（ページ全体は再読み込みしない）。読み上げ（aria-live）は段階が変わったときと
  // 完了したときだけ。経過の秒は取得の間も 1 秒ごとにここで進める。JS が無い環境では <noscript> の meta refresh が働く。
  function setupJob(panel) {
    const live = panel.querySelector("[data-job-live]");
    const note = panel.querySelector("[data-job-stale]");
    const body = () => panel.querySelector("[data-job-body]");
    const text = name => panel.dataset[name] || "";
    let skew = 0; // サーバー時刻 - ブラウザー時刻（ミリ秒）
    let inflight = false;
    let wasUnauthorized = false;
    let timers = [];
    let stage = body() ? body().dataset.stage : "";
    const tick = () => {
      const now = Math.floor((Date.now() + skew) / 1000);
      for (const el of panel.querySelectorAll("[data-since]")) {
        const next = clock(now - Number(el.dataset.since));
        if (el.textContent !== next) el.textContent = next;
      }
    };
    const signature = element => {
      const copy = element.cloneNode(true);
      copy.removeAttribute("data-now");
      for (const el of copy.querySelectorAll("[data-since]")) el.textContent = "";
      return copy.outerHTML;
    };
    const showNote = message => {
      if (!note) return;
      note.textContent = message || "";
      note.hidden = !message;
    };
    const stop = () => { for (const t of timers) clearInterval(t); timers = []; };
    const apply = doc => {
      const next = doc.querySelector("[data-job-body]");
      const current = body();
      if (!next || !current) throw new Error("fragment");
      skew = Number(next.dataset.now) * 1000 - Date.now();
      if (signature(next) !== signature(current)) current.replaceWith(document.importNode(next, true));
      if (next.dataset.stage !== stage) {
        stage = next.dataset.stage;
        if (live) live.textContent = next.dataset.announce || "";
      }
      tick();
      if (next.dataset.running !== "true") stop();
    };
    const poll = async () => {
      if (inflight || document.hidden) return;
      inflight = true;
      try {
        const response = await fetch(`/jobs/${encodeURIComponent(panel.dataset.job)}/status`, {
          cache: "no-store",
          credentials: "same-origin",
          headers: { "Accept": "text/html" },
          signal: AbortSignal.timeout(10000),
        });
        // ジョブが無くなった（再起動・履歴からの追い出し）。取得を止め、画面を読み直して「見つからない」を出す。
        if (response.status === 404) { stop(); location.reload(); return; }
        if (response.status === 401) { const error = new Error("401"); error.unauthorized = true; throw error; }
        if (!response.ok) throw new Error(String(response.status));
        apply(new DOMParser().parseFromString(await response.text(), "text/html"));
        // ログインが戻ったときは、埋め込まれている CSRF トークンが古い可能性があるので読み直す（入力欄は無い画面）。
        if (wasUnauthorized) { wasUnauthorized = false; location.reload(); return; }
        showNote("");
      } catch (error) {
        if (error && error.unauthorized) wasUnauthorized = true;
        showNote(error && error.unauthorized ? text("expired") : text("stale"));
      } finally {
        inflight = false;
      }
    };
    const initial = body();
    if (!initial || initial.dataset.running !== "true") return;
    skew = Number(initial.dataset.now) * 1000 - Date.now();
    tick();
    timers = [setInterval(() => { if (!document.hidden) tick(); }, 1000), setInterval(poll, 2000)];
    document.addEventListener("visibilitychange", () => { if (!document.hidden && timers.length) { tick(); poll(); } });
  }

  // 「アプリの更新」パネル。サーバーは Accept: application/json の POST に JSON（status・message）で答える。
  // JS が無い環境では、同じフォームが HTML の結果画面を返す（インストールの form も最初から見えている）。
  function setupUpdates(panel) {
    const status = panel.querySelector("[data-update-status]");
    const checkForm = panel.querySelector("[data-update-check]");
    const installForm = panel.querySelector("[data-update-install]");
    if (!status || !checkForm || !installForm) return;
    const buttons = [checkForm, installForm].map(form => form.querySelector("button"));
    const text = name => panel.dataset[name] || "";
    const show = message => { status.textContent = message; };
    const busy = on => {
      for (const button of buttons) { button.disabled = on; button.setAttribute("aria-busy", on ? "true" : "false"); }
    };
    // フォームを fetch で送って JSON を受ける。JSON でない応答（保護の拒否ページなど）は失敗として扱う。
    const post = async (form, timeoutMs) => {
      const response = await fetch(form.action, {
        method: "POST",
        credentials: "same-origin",
        headers: { "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams(new FormData(form)),
        signal: AbortSignal.timeout(timeoutMs),
      });
      // 認証済みの応答が返すプロセスの識別子（再起動の検知の基準。インストールの応答の値を使う）。
      instance = response.headers.get("x-scriptura-instance") || instance;
      const type = response.headers.get("content-type") || "";
      if (!response.ok || !type.includes("application/json")) throw new Error(String(response.status));
      return await response.json();
    };
    // 更新を適用して再起動すると、常駐のログインが保存されていても（Cookie は 401 にならない）新しいプロセスになる。
    // 再起動の検知は、次のどれか: 401（保存されないログイン）、サーバーが一度つながらなくなった後に 200 で応答した、
    // 認証済みの応答のプロセス識別子（`x-scriptura-instance`）がインストールの応答のときから変わった。検知したら、
    // サーバーが返した引き継ぎ鍵（この変数だけに持ち、保存しない）で /auth へ入り直す。旧サーバーがまだ同じ識別子で
    // 200 を返している間は鍵を使わない。鍵が無い、または最大 180 秒待っても再起動を検知できないときは、
    // 「トレイ（メニューバー）のアイコンから開き直してください」へ切り替える。
    let instance = "";
    const waitForRestart = async handoffKey => {
      let wasDown = false;
      const baseline = instance;
      // 締め切りは回数ではなく開始の時刻から数える（応答を待つ時間も含めて 180 秒）。
      const deadline = Date.now() + 180000;
      while (Date.now() < deadline) {
        await new Promise(resolve => setTimeout(resolve, 2000));
        try {
          const response = await fetch("/", {
            cache: "no-store",
            credentials: "same-origin",
            signal: AbortSignal.timeout(5000),
          });
          const current = response.headers.get("x-scriptura-instance") || "";
          const replaced = response.status === 200 && baseline !== "" && current !== "" && current !== baseline;
          if (response.status === 401 || (response.status === 200 && wasDown) || replaced) {
            if (handoffKey) {
              location.replace(`/auth?key=${encodeURIComponent(handoffKey)}&next=updated`);
            } else {
              show(text("msgDone"));
            }
            return;
          }
        } catch (error) {
          // 接続できないのは停止中・起動中。期限切れは応答が遅いだけのことがあるので、落ちたとは扱わない
          // （遅い旧サーバーの次の 200 を再起動と誤認して、引き継ぎ鍵を旧サーバーへ使わないため）。
          if (!error || error.name !== "TimeoutError") wasDown = true;
        }
      }
      show(text("msgDone"));
    };
    installForm.hidden = true;
    const check = async () => {
      busy(true);
      show(text("msgChecking"));
      try {
        const data = await post(checkForm, 45000);
        show(data.message);
        installForm.hidden = !(data.available && data.supported);
      } catch (_) {
        show(text("msgFailed"));
      } finally {
        busy(false);
      }
    };
    checkForm.addEventListener("submit", event => { event.preventDefault(); check(); });
    // ブラウザー標準の確認ではなく、画面の中のダイアログで確認する（フォーカスは「やめる」に置く）。
    const askConfirmation = message => new Promise(resolve => {
      const previousFocus = document.activeElement;
      const dialog = document.createElement("dialog");
      dialog.className = "confirmation-dialog";
      dialog.setAttribute("aria-labelledby", "confirmation-title");
      dialog.setAttribute("aria-describedby", "confirmation-message");
      const title = document.createElement("h2");
      title.id = "confirmation-title";
      title.textContent = text("confirmTitle");
      const body = document.createElement("p");
      body.id = "confirmation-message";
      body.textContent = message;
      const actions = document.createElement("div");
      actions.className = "confirmation-actions";
      const cancel = document.createElement("button");
      cancel.type = "button";
      cancel.className = "confirm-cancel";
      cancel.textContent = text("confirmCancel");
      cancel.autofocus = true;
      const accept = document.createElement("button");
      accept.type = "button";
      accept.className = "primary";
      accept.textContent = text("confirmOk");
      actions.append(cancel, accept);
      dialog.append(title, body, actions);
      document.body.append(dialog);
      cancel.addEventListener("click", () => dialog.close("cancel"));
      accept.addEventListener("click", () => dialog.close("confirm"));
      dialog.addEventListener("cancel", e => { e.preventDefault(); dialog.close("cancel"); });
      dialog.addEventListener("close", () => {
        const accepted = dialog.returnValue === "confirm";
        dialog.remove();
        if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
        resolve(accepted);
      }, { once: true });
      dialog.showModal();
    });
    installForm.addEventListener("submit", async event => {
      event.preventDefault();
      if (!await askConfirmation(text("confirm"))) return;
      busy(true);
      show(text("msgInstalling"));
      try {
        const data = await post(installForm, 600000);
        show(data.message);
        if (data.status === "applying") {
          installForm.hidden = true;
          if (data.restarts) { show(text("msgWaiting")); await waitForRestart(typeof data.handoff_key === "string" ? data.handoff_key : ""); }
          return;
        }
      } catch (_) {
        show(text("msgFailed"));
      }
      busy(false);
    });
    // トレイの「更新を確認」から開かれたときは、自動で確認を始める。
    if (new URLSearchParams(window.location.search).get("check_updates") === "1") check();
  }
})();
