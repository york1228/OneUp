import { after, test } from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { act, createElement } from "react";
import { createServer } from "vite";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import pkg from "../package.json" with { type: "json" };

const vite = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
  esbuild: { jsx: "automatic" },
});
after(() => vite.close());

const find = (selector) => document.querySelector(selector);
const click = (selector) => act(() => find(selector).click());
const trigger = '[aria-haspopup="menu"]';
const active = '[role="menuitemradio"][aria-checked="true"]';
const other = '[role="menuitemradio"][aria-checked="false"]';
const key = (key) =>
  act(() => {
    document.activeElement.dispatchEvent(
      new window.KeyboardEvent("keydown", { key, bubbles: true }),
    );
  });

async function renderApp(t, { theme = "system", desktop = true } = {}) {
  const { window } = new JSDOM("<div id='root'></div>", {
    url: "https://oneup.test",
  });
  const media = new window.EventTarget();
  media.matches = false;
  Object.assign(globalThis, {
    window,
    document: window.document,
    localStorage: window.localStorage,
    matchMedia: () => media,
    isTauri: desktop,
    IS_REACT_ACT_ENVIRONMENT: true,
  });
  localStorage.setItem("theme", theme);
  const { createRoot } = await import("react-dom/client");
  const { App } = await vite.ssrLoadModule("/src/main.tsx");
  const db = {
    apps: [],
    quota: { remaining: null, limit: null },
    checks: [],
    token_saved: false,
    auth_kind: null,
    github_login: null,
    oauth_available: true,
    settings: {
      last_seen_app_version: pkg.version,
      installer_mode: "Silent",
      scan_roots: [],
      exclude_patterns: ["*.bak"],
      proxy: "Direct",
      download_cache_dir: null,
      auto_clean_downloads: true,
    },
    saves: [],
    themes: [],
    skills: [],
    explorerCalls: [],
  };
  mockIPC(
    (cmd, args) => {
      switch (cmd) {
        case "list_skills":
          return structuredClone(db.skills);
        case "scan_skills":
          if (db.scanSkillsHandler) return db.scanSkillsHandler();
          return { skills: structuredClone(db.skills), discovered_roots: [] };
        case "check_skills":
          if (db.checkSkillsHandler) return db.checkSkillsHandler();
          return structuredClone(db.skills);
        case "list_skill_presets":
          return [];
        case "cli_env_status":
          return [];
        case "rollback_usage":
          return { app_count: 0, size_bytes: 0, items: [] };
        case "open_path_in_explorer":
          db.explorerCalls.push(args);
          return null;
        case "inspect_github_install":
          db.inspected = args.url;
          return structuredClone(db.preview);
        case "subscribe_release":
          db.subscribed = args;
          return "watch";
        case "mark_watch_seen": {
          const w = db.apps.find((r) => r.binding.id === args.id).binding.watch;
          w.seen_version = w.latest_version;
          break;
        }
        case "scan_local_apps":
          if (db.scanHandler) return db.scanHandler();
          return { items: [], quota: structuredClone(db.quota) };
        case "get_bootstrap_state":
          return {
            apps: structuredClone(db.apps),
            quota: structuredClone(db.quota),
            ignored: [],
            token_saved: db.token_saved,
            auth_kind: db.auth_kind,
            github_login: db.github_login,
            oauth_available: db.oauth_available,
            settings: structuredClone(db.settings),
          };
        case "list_managed_apps":
          return structuredClone(db.apps);
        case "github_quota":
          return structuredClone(db.quota);
        case "start_update":
        case "start_batch_update":
          db.checks.push(args);
          return [];
        case "get_app_icon":
          return null;
        case "set_public_web":
          for (const row of db.apps)
            if (args.repositories.includes(row.binding.repository))
              row.web_access = args.enabled ? "Public" : "Disabled";
          break;
        case "review_packages":
          db.checks.push(args);
          for (const r of db.apps)
            if (args.ids.includes(r.binding.id)) {
              r.version_only = false;
              r.report.matched_asset = "setup.exe";
            }
          return {
            items: structuredClone(
              db.apps.filter((r) => args.ids.includes(r.binding.id)),
            ),
            quota: structuredClone(db.quota),
          };
        case "check_app_update":
        case "check_updates":
          db.checks.push(args);
          return {
            items: structuredClone(db.apps),
            quota: structuredClone(db.quota),
          };
        case "get_app_detail":
          return {
            row: db.apps.find((r) => r.binding.id === args.id),
            history: [],
            rollback: null,
          };
        case "get_download_cache_status":
          return { size_bytes: 0, file_count: 0, path: "downloads" };
        case "save_settings":
          if (db.failSave) throw Error("write failed");
          db.settings = structuredClone(args.settings);
          db.saves.push(args.settings.installer_mode);
          break;
        case "set_window_theme":
          db.themes.push(args);
          return args.system ? (db.nativeTheme ?? args.theme) : args.theme;
        default:
          assert.fail(cmd);
      }
    },
    { shouldMockEvents: true },
  );
  const root = createRoot(find("#root"));
  let mount = 0;
  const reload = () =>
    act(async () => root.render(createElement(App, { key: ++mount })));
  t.after(async () => {
    await act(async () => root.unmount());
    clearMocks();
    window.close();
    for (const key of [
      "window",
      "document",
      "localStorage",
      "matchMedia",
      "isTauri",
      "IS_REACT_ACT_ENVIRONMENT",
    ])
      delete globalThis[key];
  });
  await reload();
  return {
    db,
    reload,
    changeSystem: (dark) =>
      act(() => {
        media.matches = dark;
        media.dispatchEvent(new window.Event("change"));
      }),
  };
}

test("one banner survives reopen, counts independent failures and permits only on-demand retry after reset", async (t) => {
  const { db, reload } = await renderApp(t);
  const row = (id, state, error) => ({
    binding: {
      id,
      name: id,
      verified: true,
      repository: "org/" + id,
      executable: id + ".exe",
      mode: "UserInstaller",
    },
    report: {
      status: "Error",
      latest: "v1.2.3",
      error,
      local: { normalized: "1.0.0" },
      app: { updater_hints: [] },
      evidence: [],
    },
    sources: [],
    checked_at: 100000,
    check_state: state,
  });
  db.apps = [
    row("first", "Limited", "GitHub 已暂停检查，请在恢复后重试"),
    row("second", "Deferred", "等待 GitHub 恢复后检查"),
    row("third", "Failed", "程序路径无效"),
  ];
  const clock = t.mock.method(Date, "now", () => 200000000);
  db.quota = { remaining: 0, limit: 60, retry_at: 200060 };
  await reload();
  assert.equal(document.querySelectorAll(".check-notice").length, 1);
  const banner = find(".check-notice");
  assert.match(banner.textContent, /1 款检查失败，2 款未检查/);
  assert.match(banner.textContent, /1 分/);
  assert.equal(find('[aria-label="强制刷新全部软件"]'), null);
  assert.doesNotMatch(find("header").textContent, /强制刷新/);
  assert.equal(document.querySelectorAll(".row-reason").length, 1);
  assert.match(find(".row-reason").textContent, /程序路径无效/);
  assert.doesNotMatch(find("main").textContent, /0 项可更新/);
  clock.mock.mockImplementation(() => 200061000);
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 1100));
  });
  assert.match(banner.textContent, /现在可以重试/);
  assert.deepEqual(db.checks, []);
  db.quota = { remaining: 55, limit: 60 };
  db.apps = db.apps.map((row) => ({
    ...row,
    check_state: "Checked",
    report: { ...row.report, error: null, status: "Current" },
  }));
  await click(".check-notice button");
  assert.equal(db.checks.length, 1);
  assert.equal(find(".check-notice"), null);
  assert.equal(document.querySelectorAll(".status").length, 3);
});

test("install menu focuses the selection, navigates, and dismisses without saving", async (t) => {
  const { db } = await renderApp(t);
  assert.equal(find(trigger).ariaExpanded, "false");
  await click(trigger);
  assert.equal(find(trigger).ariaExpanded, "true");
  assert.match(find(active).textContent, /静默安装推荐/);
  assert.equal(document.activeElement, find(active));
  await key("ArrowDown");
  assert.equal(document.activeElement, find(other));
  await key("Escape");
  assert.equal(find('[role="menu"]'), null);
  assert.equal(document.activeElement, find(trigger));
  await click(trigger);
  await act(() => {
    find("main").dispatchEvent(
      new window.PointerEvent("pointerdown", { bubbles: true }),
    );
  });
  assert.equal(find(trigger).ariaExpanded, "false");
  assert.deepEqual(db.saves, []);
});

test("sidebar and Settings share the saved mode across remounts and roll back failed saves", async (t) => {
  const { db, reload } = await renderApp(t);
  await click("nav button:last-child");
  await click(trigger);
  await click(other);
  assert.equal(find('[role="menu"]'), null);
  assert.equal(document.activeElement, find(trigger));
  assert.match(find(trigger).textContent, /弹出向导/);
  assert.equal(
    find('input[name="installer_mode"]:checked').value,
    "Interactive",
  );
  assert.deepEqual(db.settings.exclude_patterns, ["*.bak"]);
  assert.equal(db.settings.proxy, "Direct");
  await reload();
  assert.match(find(trigger).textContent, /弹出向导/);
  await click("nav button:last-child");
  await click('input[value="Silent"]');
  assert.match(find(trigger).textContent, /静默安装/);
  await click(trigger);
  assert.match(find(active).textContent, /静默安装/);
  db.failSave = true;
  await click(other);
  assert.match(find(trigger).textContent, /静默安装/);
  assert.equal(find('input[name="installer_mode"]:checked').value, "Silent");
  assert.match(find('[role="status"]').textContent, /未能保存/);
  assert.deepEqual(db.saves, ["Interactive", "Silent"]);
});

test("saved and explicit themes sync to the native window; only system mode tracks OS changes", async (t) => {
  const { db, changeSystem } = await renderApp(t, { theme: "dark" });
  assert.equal(document.documentElement.dataset.theme, "dark");
  await click('[aria-label="浅色"]');
  await changeSystem(true);
  assert.equal(document.documentElement.dataset.theme, "light");
  await click('[aria-label="跟随系统"]');
  assert.equal(document.documentElement.dataset.theme, "dark");
  await changeSystem(false);
  assert.equal(document.documentElement.dataset.theme, "light");
  await click('[aria-label="深色"]');
  assert.equal(localStorage.getItem("theme"), "dark");
  assert.deepEqual(db.themes, [
    { theme: "dark", system: false },
    { theme: "light", system: false },
    { theme: "dark", system: true },
    { theme: "light", system: true },
    { theme: "dark", system: false },
  ]);
});

test("system mode uses the native result while WebView2 still reports the previous override", async (t) => {
  const { db, changeSystem } = await renderApp(t, { theme: "dark" });
  await changeSystem(true);
  db.nativeTheme = "light";
  await click('[aria-label="跟随系统"]');
  assert.equal(document.documentElement.dataset.theme, "light");

  const pending = Promise.withResolvers();
  db.nativeTheme = pending.promise;
  await changeSystem(false);
  await click('[aria-label="深色"]');
  await act(async () => pending.resolve("light"));
  assert.equal(document.documentElement.dataset.theme, "dark");
});

test("browser preview applies themes without native IPC", async (t) => {
  const { db, changeSystem } = await renderApp(t, { desktop: false });
  await changeSystem(true);
  assert.equal(document.documentElement.dataset.theme, "dark");
  await click('[aria-label="浅色"]');
  assert.equal(document.documentElement.dataset.theme, "light");
  assert.deepEqual(db.themes, []);
});
test("primary pause allows known public checks and single checks but secondary stops them", async (t) => {
  const { db, reload } = await renderApp(t);
  db.apps = Array.from({ length: 9 }, (_, i) => ({
    binding: {
      id: "app" + i,
      name: "app" + i,
      repository: "org/app" + i,
      verified: i > 1,
      mode: "UserInstaller",
      executable: "a.exe",
    },
    report: {
      status: "Scanned",
      error: null,
      app: { updater_hints: [] },
      evidence: [],
    },
    sources: [],
    web_access: "Public",
    check_state: i ? "Deferred" : "Limited",
  }));
  db.quota = { remaining: 0, retry_at: Date.now() / 1000 + 300 };
  await reload();
  const check = '[title="五分钟内重复检查会使用缓存"]';
  assert.equal(find(check).disabled, false);
  assert.match(find(".tabs").textContent, /尚未确认/);
  assert.match(find(".tabs").textContent, /异常\s*0/);
  assert.match(find(".tabs").textContent, /待核对\s*2/);
  await click(check);
  assert.doesNotMatch(document.body.textContent, /哪些是公开仓库/);
  assert.equal(db.checks.length, 1);
  await click('[aria-label="查看 app2 详情"]');
  const button = Array.from(
    document.querySelectorAll(".drawerbody button"),
  ).find((b) => b.textContent === "检查更新");
  assert.ok(button && !button.disabled);
  await act(() => button.click());
  assert.equal(db.checks[1].id, "app2");
  db.quota.secondary = true;
  await reload();
  assert.equal(find(check).disabled, true);
});
test("nine apps, five discoveries, two sources overlap, expiry and targeted review", async (t) => {
  const { db, reload } = await renderApp(t);
  const clock = t.mock.method(Date, "now", () => 200000000);
  db.apps = Array.from({ length: 9 }, (_, i) => ({
    binding: {
      id: "a" + i,
      name: i === 2 ? "BatteryHub" : "app" + i,
      repository: "org/app" + i,
      verified: i >= 2,
      mode: "UserInstaller",
      executable: "a.exe",
    },
    report: {
      status: i < 5 ? "UpdateAvailable" : "Current",
      latest: i < 5 ? "v1.1.5" : "v1.1.4",
      local: { normalized: "1.1.4" },
      app: { updater_hints: [] },
      evidence: [],
    },
    sources: [],
    web_access: "Public",
    version_only: true,
    check_state: "Cached",
  }));
  db.quota = { remaining: 0, retry_at: 200060 };
  await reload();
  assert.match(
    find(".package-summary").textContent,
    /发现 5 款新版.*5 款待核对安装包.*0 款可安装/,
  );
  assert.equal(
    [...document.querySelectorAll("article button")].filter(
      (b) => b.textContent === "确认来源",
    ).length,
    2,
  );
  assert.equal(find(".package-summary button").disabled, false);
  assert.equal(find(".check-notice"), null);
  db.quota.secondary = true;
  await reload();
  assert.equal(find(".package-summary button"), null);
  assert.match(find(".check-notice").textContent, /暂时|暂停/);
  clock.mock.mockImplementation(() => 200061000);
  db.quota = { remaining: 52 };
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 1100));
  });
  assert.doesNotMatch(
    find(".check-notice").textContent,
    /已用完|强制刷新也会等待|已暂停/,
  );
  assert.deepEqual(db.checks, []);
  const one = [...document.querySelectorAll("article")].find((el) =>
    el.textContent.includes("BatteryHub"),
  );
  await act(() =>
    [...one.querySelectorAll("button")]
      .find((b) => b.textContent === "核对安装包")
      .click(),
  );
  assert.deepEqual(db.checks, [{ ids: ["a2"] }]);
  await click(".package-summary button");
  assert.deepEqual(db.checks[1], { ids: ["a0", "a1", "a3", "a4"] });
  assert.match(
    find(".package-summary").textContent,
    /0 款待核对安装包.*3 款可安装/,
  );
  assert.equal(find(".package-summary button"), null);
  db.apps[0].web_access = "Unconfirmed";
  await reload();
  await click('[title="五分钟内重复检查会使用缓存"]');
  assert.deepEqual(db.checks[2], {});
  assert.doesNotMatch(document.body.textContent, /哪些是公开仓库/);
});
test("verified public digests keep single, selected and detail actions available during a primary pause", async (t) => {
  const { db, reload } = await renderApp(t);
  db.quota = { remaining: 0, limit: 60, retry_at: Date.now() / 1000 + 500 };
  const digest = "sha256:" + "a".repeat(64);
  db.apps = Array.from({ length: 3 }, (_, i) => ({
    binding: {
      id: "a" + i,
      name: "App" + i,
      verified: i !== 2,
      repository: "org/app" + i,
      mode: "UserInstaller",
      executable: "a.exe",
    },
    report: {
      status: "UpdateAvailable",
      latest: "v2.0.0",
      matched_asset: "setup.exe",
      local: { normalized: "1.0.0" },
      app: { updater_hints: [] },
      evidence: [],
    },
    reviewed_digest: digest,
    reviewed_manifest: null,
    web_access: "Public",
    version_only: false,
    check_state: "Checked",
    sources: [],
  }));
  await reload();
  assert.equal(find(".check-notice"), null);
  assert.match(find(".package-summary").textContent, /2 款可安装/);
  const byText = (sel, str) =>
    [...document.querySelectorAll(sel)].find((b) =>
      b.textContent.startsWith(str),
    );
  await act(() => byText("article button", "更新").click());
  assert.equal(db.checks[0].target.reviewed_digest, digest);
  await click('[aria-label="选择 App0"]');
  await click('[aria-label="选择 App1"]');
  await act(() => byText("header button", "更新已选").click());
  assert.deepEqual(
    db.checks[1].targets.map((x) => x.id),
    ["a0", "a1"],
  );
  await click('[aria-label="查看 App0 详情"]');
  assert.equal(byText(".drawerbody button", "立即更新").disabled, false);
  db.quota.secondary = true;
  await reload();
  assert.equal(byText("header button", "全部更新").disabled, true);
  assert.equal(byText("article button", "更新"), undefined);
});

test("missing checksum softens main row, unconfirmed apps hide checksum row errors, and Current version_only renders green 最新版", async (t) => {
  const { db, reload } = await renderApp(t);
  db.apps = [
    {
      binding: {
        id: "missing",
        name: "NoSumApp",
        verified: true,
        repository: "org/nosum",
        executable: "nosum.exe",
        mode: "UserInstaller",
      },
      report: {
        status: "UpdateAvailable",
        latest: "v2.0.0",
        matched_asset: "NoSum-Setup.exe",
        local: { normalized: "1.0.0" },
        error: "作者未提供 SHA-256 校验信息，请前往发布页手动更新",
        app: { updater_hints: [] },
        evidence: [],
      },
      sources: [],
      check_state: "Checked",
      version_only: false,
    },
    {
      binding: {
        id: "fresh",
        name: "FreshApp",
        verified: false,
        repository: "org/fresh",
        executable: "fresh.exe",
        mode: "UserInstaller",
      },
      report: {
        status: "UpdateAvailable",
        latest: "v2.0.0",
        matched_asset: "Fresh-Setup.exe",
        local: { normalized: "1.0.0" },
        error: "存在多份可能适用的校验文件，请手动核对发布页",
        app: { updater_hints: [] },
        evidence: [],
      },
      sources: [],
      check_state: "Checked",
      version_only: false,
    },
    {
      binding: {
        id: "bad",
        name: "BadDigestApp",
        verified: true,
        repository: "org/bad",
        executable: "bad.exe",
        mode: "UserInstaller",
      },
      report: {
        status: "UpdateAvailable",
        latest: "v2.0.0",
        matched_asset: "Bad-Setup.exe",
        local: { normalized: "1.0.0" },
        error: "安装包摘要格式异常，请手动核对发布页",
        app: { updater_hints: [] },
        evidence: [],
      },
      sources: [],
      check_state: "Checked",
      version_only: false,
    },
    {
      binding: {
        id: "cur",
        name: "CurrentApp",
        verified: true,
        repository: "org/cur",
        executable: "cur.exe",
        mode: "UserInstaller",
      },
      report: {
        status: "Current",
        latest: "v1.0.0",
        local: { normalized: "1.0.0" },
        error: null,
        app: { updater_hints: [] },
        evidence: [],
      },
      sources: [],
      check_state: "Checked",
      version_only: true,
    },
  ];
  await reload();
  const rowBy = (name) =>
    [...document.querySelectorAll("article")].find((el) =>
      el.textContent.includes(name),
    );
  assert.match(rowBy("NoSumApp").querySelector(".status").className, /\bg4\b/);
  assert.equal(
    rowBy("NoSumApp").querySelector(".status").textContent,
    "需手动更新",
  );
  assert.equal(rowBy("NoSumApp").querySelector(".row-reason"), null);
  assert.equal(rowBy("FreshApp").querySelector(".row-reason"), null);
  assert.match(
    rowBy("BadDigestApp").querySelector(".status").className,
    /\bg3\b/,
  );
  assert.match(
    rowBy("BadDigestApp").querySelector(".row-reason").className,
    /\bdanger\b/,
  );
  assert.match(
    rowBy("CurrentApp").querySelector(".status").className,
    /\bg2\b/,
  );
  assert.equal(
    rowBy("CurrentApp").querySelector(".status").textContent,
    "最新版",
  );
  // Clicking NoSumApp opens drawer with calm amber explanation
  await act(() =>
    rowBy("NoSumApp")
      .querySelector('[aria-label="查看 NoSumApp 详情"]')
      .click(),
  );
  const drawerError = find(".drawerbody p.amber");
  assert.ok(drawerError && /作者未提供 SHA-256/.test(drawerError.textContent));
});

test("scan toolbar button stays highlighted while scanning and resets on completion and error", async (t) => {
  const { db } = await renderApp(t);
  let resolveScan;
  db.scanHandler = () =>
    new Promise((resolve) => {
      resolveScan = () =>
        resolve({ items: [], quota: { remaining: null, limit: null } });
    });
  const scanBtn = () =>
    [...document.querySelectorAll("header .actions button")].find((b) =>
      /扫描本机|扫描中…/.test(b.textContent),
    );
  await act(async () => {
    scanBtn().click();
  });
  assert.equal(scanBtn().getAttribute("aria-busy"), "true");
  assert.equal(scanBtn().textContent, "扫描中…");
  assert.ok(scanBtn().querySelector(".animate-spin"));
  await act(async () => {
    resolveScan();
  });
  assert.equal(scanBtn().getAttribute("aria-busy"), null);
  assert.equal(scanBtn().textContent, "扫描本机");
  assert.equal(scanBtn().disabled, false);

  // Error path resets cleanly too
  db.scanHandler = () => Promise.reject(new Error("scan boom"));
  await act(async () => {
    scanBtn().click();
  });
  assert.equal(scanBtn().getAttribute("aria-busy"), null);
  assert.equal(scanBtn().textContent, "扫描本机");
  assert.equal(scanBtn().disabled, false);
});

test("settings shows 3-tier auth status, OAuth guide toggle, prefilled token link, and reopens onboarding", async (t) => {
  const { db, reload } = await renderApp(t);
  await click("nav button:last-child");
  assert.match(find("#github-token").textContent, /当前：免登录 · 60次\/小时/);
  assert.match(find("#github-token").textContent, /Enable Device Flow/);
  assert.match(find("#github-token").textContent, /去创建 GitHub Token/);
  assert.equal(find(".oauth-guide").open, false);

  db.oauth_available = false;
  await reload();
  await click("nav button:last-child");
  assert.equal(find(".oauth-guide").open, true);

  db.oauth_available = true;
  db.token_saved = true;
  db.auth_kind = "OAuth";
  db.github_login = "octocat";
  await reload();
  await click("nav button:last-child");
  assert.match(
    find("#github-token").textContent,
    /已绑定 GitHub \(@octocat\) · 5,000次\/小时/,
  );
  assert.equal(find(".oauth-guide").open, false);

  const reopen = [...document.querySelectorAll("button")].find((b) =>
    b.textContent.includes("重新查看新手引导"),
  );
  assert.ok(reopen);
  await act(() => reopen.click());
  assert.ok(find('[role="dialog"][aria-label="欢迎使用 OneUp"]'));
  await click(".ob-stepper button:nth-child(2)");
  assert.match(find(".ob-slide-title").textContent, /先保护再更新/);
  await click(".ob-stepper button:nth-child(3)");
  assert.match(find(".ob-slide-title").textContent, /彻底告别限流/);
  await click(".ob-auth-tab:nth-child(2)");
  assert.match(find(".ob-foot .primary").textContent, /去创建 GitHub Token/);
  await click(".ob-head button");
  assert.equal(find('[role="dialog"][aria-label="欢迎使用 OneUp"]'), null);
});

const action = (label, parent = "") =>
  [...document.querySelectorAll(parent + " button")].find((b) =>
    b.textContent.includes(label),
  );
const press = (label, parent) => act(async () => action(label, parent).click());
const preview = {
  repository: "org/demo",
  repo_name: "demo",
  tag_name: "v2",
  release_notes: "Details",
  release_url: "https://github.com/org/demo/releases/tag/v2",
  local_state: { status: "NotInstalled" },
  candidates: [],
  suggested_dir: "D:\\My Apps\\demo",
  default_install_dir: "D:\\My Apps\\demo",
};
async function inspectDemo(db, candidates) {
  db.preview = { ...preview, candidates };
  await press("关注 / 安装", "header");
  assert.match(find(".modal").textContent, /从 GitHub 关注或安装/);
  assert.equal(
    find('[role="tab"][aria-selected="true"]').textContent,
    "GitHub 链接",
  );
  assert.ok(action("绑定本地程序"));
  const input = find(".modal input");
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      window.HTMLInputElement.prototype,
      "value",
    ).set.call(input, "org/demo");
    input.dispatchEvent(new window.Event("input", { bubbles: true }));
  });
  await press("识别项目");
}
const setup = {
  name: "demo-setup.exe",
  label: "安装版",
  mode: "UserInstaller",
  checksum: "OfficialDigest",
  recommended: true,
};
test("source-only releases can be followed without a download", async (t) => {
  const { db } = await renderApp(t);
  await inspectDemo(db, []);
  assert.ok(action("安装到本机").disabled);
  await press("加入关注");
  assert.deepEqual(db.subscribed, {
    url: preview.release_url,
    notes: "Details",
  });
  assert.equal(db.checks.length, 0);
});
test("fresh installation uses a local wizard preference and a silent-only directory", async (t) => {
  const { db } = await renderApp(t);
  await inspectDemo(db, [setup]);
  await press("安装到本机");
  assert.ok(action("弹出向导", ".modal").classList.contains("tint"));
  assert.equal(find('[aria-label="安装位置"]'), null);
  await press("静默安装", ".modal");
  assert.equal(find('[aria-label="安装位置"]').value, preview.suggested_dir);
  assert.ok(action("选择文件夹", ".modal"));
  await press("弹出向导", ".modal");
  assert.equal(find('[aria-label="安装位置"]'), null);
  assert.deepEqual(db.saves, []);
});
test("watch tab, batch exclusion, mark read and conversion from the drawer", async (t) => {
  const { db, reload } = await renderApp(t);
  db.preview = { ...preview, candidates: [setup], watching: true };
  db.apps = [
    {
      binding: {
        id: "watch",
        name: "demo",
        repository: "org/demo",
        watch: {
          seen_version: "v1",
          latest_version: "v2",
          release_url: preview.release_url,
        },
        verified: true,
        executable: "",
        mode: "Portable",
      },
      report: {
        status: "UpdateAvailable",
        latest: "v2",
        matched_asset: "stale.exe",
      },
      notes: "Details",
      check_state: "Checked",
    },
  ];
  await reload();
  await press("仅关注", ".tabs");
  assert.equal(find("article input"), null);
  assert.ok(action("全部更新", "header").disabled);
  assert.match(find("article").textContent, /有新发布 v2/);
  await click("article");
  for (const label of [
    "检查更新",
    "标记已读",
    "查看发布页",
    "取消关注",
    "下载并安装到本地",
  ])
    assert.ok(action(label, ".drawer"));
  assert.match(
    find(".drawer").textContent,
    /上次已读版本.*最新发布版本.*Details/,
  );
  await press("标记已读", ".drawer");
  assert.equal(action("标记已读", ".drawer"), undefined);
  await press("下载并安装到本地", ".drawer");
  assert.equal(db.inspected, "org/demo");
  assert.ok(action("校验并安装", ".modal"));
  assert.ok(action("弹出向导", ".modal").classList.contains("tint"));
});

test("AI Skills drawer stays interactive, opens folder, and exits cleanly via close button, Esc, backdrop, and rapid switch", async (t) => {
  const { db, reload } = await renderApp(t);
  const makeSkill = (id, name, path) => ({
    id,
    name,
    description: `${name} description`,
    canonical_path: path,
    entries: [
      {
        tool_label: "Codex",
        preset_id: "codex",
        link_path: path,
        is_symlink: false,
      },
    ],
    shared_symlink: false,
    source: { kind: "local" },
    status: "Local",
    checked_at: null,
    remote_ref: null,
    remote_version: null,
    summary: null,
    changed_files: [],
    diff_preview: null,
    diff_truncated: false,
    local_modified: [],
    skipped_ref: null,
    error: null,
    rollback: null,
  });
  db.skills = [
    makeSkill(
      "skill-ppt",
      "codex-ppt",
      "C:\\Users\\demo\\.codex/skills\\codex-ppt",
    ),
    makeSkill(
      "skill-pdf",
      "pdf-helper",
      "C:\\Users\\demo\\.codex/skills\\pdf-helper",
    ),
  ];
  await reload();
  await click("nav button:nth-child(2)");
  assert.match(find("main").textContent, /codex-ppt/);

  // Open skill drawer -> mounted as sibling of <main>, never inside inert <main>
  const firstRow = [...document.querySelectorAll("article")].find((el) =>
    el.textContent.includes("codex-ppt"),
  );
  await act(async () => firstRow.click());
  const overlay = find(".overlay.slide");
  assert.ok(overlay);
  assert.equal(find("main").contains(overlay), false);
  assert.equal(find("main").inert, true);
  assert.match(find(".drawerbody").textContent, /C:\\Users\\demo\\\.codex\\skills\\codex-ppt/);

  // Open folder button works directly
  await press("打开技能目录", ".drawer");
  assert.deepEqual(db.explorerCalls, [{ location: "skill", id: "skill-ppt" }]);

  // Close via X button -> enters is-closing, immediately releases main.inert, unmounts after exit
  await click('.drawer [aria-label="关闭"]');
  assert.ok(find(".overlay.slide.is-closing"));
  assert.equal(find("main").inert, false);
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 360));
  });
  assert.equal(find(".overlay.slide"), null);

  // Re-open and close via Escape key
  await act(async () => firstRow.click());
  assert.ok(find(".overlay.slide"));
  assert.equal(find("main").inert, true);
  await act(async () => {
    window.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  assert.ok(find(".overlay.slide.is-closing"));
  assert.equal(find("main").inert, false);
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 360));
  });
  assert.equal(find(".overlay.slide"), null);

  // Re-open, click backdrop to start closing, then immediately click another skill mid-exit
  await act(async () => firstRow.click());
  await act(async () => {
    find(".overlay.slide").dispatchEvent(
      new window.MouseEvent("mousedown", { bubbles: true }),
    );
  });
  assert.ok(find(".overlay.slide.is-closing"));
  const secondRow = [...document.querySelectorAll("article")].find((el) =>
    el.textContent.includes("pdf-helper"),
  );
  await act(async () => secondRow.click());
  assert.equal(find(".overlay.slide.is-closing"), null);
  assert.match(find(".drawer h2").textContent, /pdf-helper/);
  assert.equal(find("main").inert, true);
});

test("AI Skills scan highlights active button without locking Settings radio options", async (t) => {
  const { db } = await renderApp(t);
  let resolveScan;
  db.scanSkillsHandler = () =>
    new Promise((resolve) => {
      resolveScan = () => resolve({ skills: [], discovered_roots: [] });
    });

  await click("nav button:nth-child(2)");
  const toolbarScan = () =>
    [...document.querySelectorAll(".skill-toolbar button")].find((b) =>
      /扫描技能目录|扫描中…/.test(b.textContent),
    );
  await act(async () => {
    toolbarScan().click();
  });
  assert.equal(toolbarScan().getAttribute("aria-busy"), "true");
  assert.equal(toolbarScan().textContent, "扫描中…");
  assert.ok(toolbarScan().querySelector(".animate-spin"));

  // Switch to Settings while AI Skills scan is still in progress
  await click("nav button:last-child");
  const fieldset = find("fieldset.settings");
  assert.equal(fieldset.disabled, false);
  const interactiveRadio = find('input[name="installer_mode"][value="Interactive"]');
  assert.equal(interactiveRadio.disabled, false);
  await click('input[name="installer_mode"][value="Interactive"]');
  assert.equal(db.settings.installer_mode, "Interactive");
  assert.deepEqual(db.saves, ["Interactive"]);

  // Return to AI Skills and settle scan (success + failure both reset cleanly)
  await click("nav button:nth-child(2)");
  await act(async () => {
    resolveScan();
  });
  assert.equal(toolbarScan().getAttribute("aria-busy"), null);
  assert.equal(toolbarScan().textContent, "扫描技能目录");
  assert.equal(toolbarScan().disabled, false);

  db.scanSkillsHandler = () => Promise.reject(new Error("skills scan boom"));
  await act(async () => {
    toolbarScan().click();
  });
  assert.equal(toolbarScan().getAttribute("aria-busy"), null);
  assert.equal(toolbarScan().textContent, "扫描技能目录");
  assert.equal(toolbarScan().disabled, false);
});
