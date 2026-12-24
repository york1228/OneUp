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
  };
  mockIPC(
    (cmd, args) => {
      switch (cmd) {
        case "get_bootstrap_state":
          return {
            apps: [],
            ignored: [],
            token_saved: false,
            settings: structuredClone(db.settings),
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
