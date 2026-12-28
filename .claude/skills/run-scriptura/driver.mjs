// 隔離した SCRIPTURA_HOME で管理画面（debug 版）を起動し、headless Chrome の CDP で監視フォルダーを追加する。
// hook の登録・AI の実行・push はしない。
// 使い方（リポジトリ直下）: bun --no-env-file .claude/skills/run-scriptura/driver.mjs [出力先フォルダー]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const EXE = path.join(REPO, "target/debug/scriptura.exe");
const CHROME = process.env.CHROME_PATH ?? path.join(process.env.ProgramFiles, "Google/Chrome/Application/chrome.exe");
const outDir = path.resolve(process.argv[2] ?? path.join(os.tmpdir(), "run-scriptura"));
fs.mkdirSync(outDir, { recursive: true });
const work = fs.mkdtempSync(path.join(outDir, "work-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, fn, ms = 30000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) throw new Error(`時間切れ: ${what}`);
    await sleep(200);
  }
}

const watched = path.join(work, "projects");
const demo = path.join(watched, "demo-repo");
fs.mkdirSync(demo, { recursive: true });
execFileSync("git", ["init", "-q", "-b", "main", demo]);
const env = { ...process.env, SCRIPTURA_HOME: path.join(work, "scriptura-home"),
  CLAUDE_CONFIG_DIR: path.join(work, "claude"), USERPROFILE: path.join(work, "user") };
delete env.SCRIPTURA_CONFIG;
delete env.SCRIPTURA_DB;

let app, chrome, ws;
try {
  app = spawn(EXE, ["ui", "--port", "0", "--no-open"], { env, cwd: work });
  let out = "";
  app.stdout.on("data", (d) => (out += d));
  app.stderr.on("data", (d) => (out += d));
  // 使い捨て鍵つきの URL。画面や記録には出さない
  const auth = await until("管理画面の起動", () => {
    if (app.exitCode !== null) throw new Error(`起動失敗:\n${out}`);
    return out.match(/(http:\/\/127\.0\.0\.1:\d+\/auth\?key=[0-9a-f]+)/)?.[1];
  });
  const base = new URL("/", auth).href;
  console.log(`起動: PID ${app.pid} ${base}`);

  const profile = path.join(work, "chrome-profile");
  fs.mkdirSync(profile);
  // Windows アカウントのロック防止: 起動前に Local State を書く（省かない）
  fs.writeFileSync(path.join(profile, "Local State"), JSON.stringify({
    password_manager: { os_password_blank: false, os_password_last_changed: "9223372036854775000" },
  }));
  chrome = spawn(CHROME, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`,
    "--no-first-run", "--window-size=1280,900", "about:blank"], { stdio: "ignore" });
  const portFile = path.join(profile, "DevToolsActivePort");
  const port = await until("Chrome", () => fs.existsSync(portFile) && fs.readFileSync(portFile, "utf8").split("\n")[0]);
  const target = await until("ページ", async () =>
    (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.type === "page"));
  ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((ok, ng) => { ws.onopen = ok; ws.onerror = ng; });
  let seq = 0;
  const pending = new Map();
  const errors = [];
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id) pending.get(m.id)(m);
    else if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.text);
  };
  const cdp = (method, params = {}) => new Promise((ok, ng) => {
    pending.set(++seq, (m) => (m.error ? ng(new Error(m.error.message)) : ok(m.result)));
    ws.send(JSON.stringify({ id: seq, method, params }));
  });
  const js = async (expression) => (await cdp("Runtime.evaluate", { expression, returnByValue: true })).result.value;
  await cdp("Runtime.enable");
  await cdp("Page.enable");

  await cdp("Page.navigate", { url: auth });
  await until("認証後の画面", () => js(`!location.pathname.startsWith("/auth") && !!document.querySelector("nav")`));
  await cdp("Page.navigate", { url: new URL("watch", base).href });
  await until("監視フォルダー画面", () => js(`!!document.querySelector('form[action="/repos/watch/add"]')`));
  // 代表操作: 監視フォルダーを入力して追加する
  await js(`{ const f = document.querySelector('form[action="/repos/watch/add"]');
    f.path.value = ${JSON.stringify(watched)}; f.requestSubmit(); }`);
  // 範囲が広がる操作は確認画面が 1 回挟まる
  await until("確認画面", () => js(`[...document.querySelectorAll("button")].some(b => b.textContent.trim() === "実行する")`));
  await js(`[...document.querySelectorAll("button")].find(b => b.textContent.trim() === "実行する").click()`);
  await until("追加の反映", () => js(`document.readyState === "complete"
    && ![...document.querySelectorAll("button")].some(b => b.textContent.trim() === "実行する")
    && document.body.innerText.toLowerCase().includes(${JSON.stringify(path.basename(work).toLowerCase())})`));
  const png = path.join(outDir, "scriptura.png");
  fs.writeFileSync(png, Buffer.from((await cdp("Page.captureScreenshot")).data, "base64"));
  console.log(`撮影: ${png}`);
  if (errors.length) throw new Error(`画面の例外: ${errors.join(" / ")}`);

  // 同じ設定を CLI で読み戻す
  const list = execFileSync(EXE, ["watch", "list", "--json"], { env, cwd: work, encoding: "utf8" });
  if (!list.includes("projects")) throw new Error(`watch list に反映されていない: ${list}`);
  console.log(`watch list: ${list.trim().slice(0, 300)}\nOK`);
} finally {
  ws?.close();
  for (const p of [chrome, app]) {
    if (p && p.exitCode === null) { p.kill(); await new Promise((r) => p.once("exit", r)); }
  }
  await sleep(500);
  fs.rmSync(work, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
}
