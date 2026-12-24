import { test, after } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "vite";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { api } from "../src/api.ts";
import { ready } from "../src/state.ts";

const server = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
  esbuild: { jsx: "automatic" },
});
after(() => server.close());
const { RollbackButton, RollbackBody, BackupStorage, clearBackups } =
  await server.ssrLoadModule("/src/rollback.tsx");
const render = (component, props) =>
  renderToStaticMarkup(createElement(component, props));
const source = (file) =>
  readFileSync(new URL("../src/" + file, import.meta.url), "utf8");
const body = (phase) =>
  render(RollbackBody, {
    name: "Demo",
    version: "1.1.4",
    installer: true,
    phase,
  });
const info = {
  from_version: "1.1.4",
  expires_at: Date.now() / 1000 + 60,
  generation: "generation",
};

test("only detail offers an unexpired backend-validated rollback", () => {
  assert.match(
    source("overlays.tsx"),
    /<RollbackButton[\s\S]+?info=\{backup\}/,
  );
  assert.doesNotMatch(source("main.tsx"), /<RollbackButton|回退到 v/);
  assert.match(render(RollbackButton, { info }), /回退到 v1\.1\.4/);
  for (const invalid of [
    null,
    {},
    { ...info, generation: "" },
    { ...info, expires_at: Date.now() / 1000 - 1 },
  ]) {
    assert.equal(render(RollbackButton, { info: invalid }), "");
  }
});

test("confirmation explains preserved settings, one use and possible format changes", () => {
  const html = body({ status: "Confirm" });
  for (const copy of [
    "仅恢复程序本身",
    "保留你的设置与数据",
    "配置格式",
    "只能使用一次",
    "确认回退",
  ]) {
    assert.ok(html.includes(copy));
  }
  assert.doesNotMatch(html, /卸载并安装/);
});

test("restoring and download progress show stage, percentage and live speed without another submit", () => {
  const progress = (stage) =>
    body({
      status: "Running",
      progress: { id: "demo", stage, downloaded_bytes: 100, total_bytes: 400 },
      rate: "1.8 MB/s",
    });
  assert.match(progress("Queued"), /正在准备旧版安装包/);
  assert.match(progress("Installing"), /正在恢复旧版程序/);
  assert.match(progress("Downloading"), /aria-valuenow="25"/);
  assert.match(progress("Downloading"), /1\.8 MB\/s/);
  assert.doesNotMatch(progress("Installing"), /确认回退|卸载并安装/);
});

test("blocked downgrade requires a second confirmation and interrupted reinstall exposes the retained file", () => {
  const installer = "downloads/recovery/package.exe";
  const fallback = body({
    status: "ConfirmUninstall",
    installer,
    confirmation: "choice",
  });
  assert.match(fallback, /已下载并校验/);
  assert.match(fallback, /不要勾选删除设置/);
  assert.match(fallback, /卸载并安装旧版/);
  const failed = body({
    status: "Interrupted",
    reason: "已取消安装",
    installer,
  });
  assert.match(failed, /已取消安装/);
  assert.ok(failed.includes(installer));
  assert.match(failed, /打开安装包位置/);
  assert.doesNotMatch(failed, /卸载并安装旧版/);
});

test("backup storage reports size and count and only clears after confirmation", async () => {
  let usage = { app_count: 2, size_bytes: 12300000 };
  const view = () => render(BackupStorage, { usage });
  assert.match(view(), /12\.3 MB（2 款软件）/);
  assert.match(view(), /14 天后自动清理/);
  let cleared = 0;
  const clear = async () => cleared++;
  const set = (next) => (usage = next);
  await clearBackups(set, async () => false, clear);
  assert.equal(cleared, 0);
  assert.equal(usage.app_count, 2);
  await clearBackups(set, async () => true, clear);
  assert.equal(cleared, 1);
  assert.match(view(), /0 MB（0 款软件）/);
  assert.match(view(), /disabled=""/);
});

test("rollback sends only the snapshot and optional confirmation, then refreshes without a skip", async (t) => {
  const calls = [];
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: async (cmd, payload) => {
        calls.push([cmd, payload]);
        if (cmd === "get_bootstrap_state")
          return {
            apps: [
              {
                binding: { skipped_tag: null },
                report: {
                  local: { normalized: "1.1.4" },
                  status: "UpdateAvailable",
                  latest: "v1.1.5",
                  matched_asset: "demo.exe",
                },
              },
            ],
          };
        return { status: "Completed", version: "1.1.4" };
      },
    },
  };
  t.after(() => delete globalThis.window);
  await api.rollback("demo", info.generation, null);
  await api.rollback("demo", info.generation, "choice");
  const row = (await api.boot()).apps[0];
  assert.equal(ready(row), true);
  assert.equal(row.binding.skipped_tag, null);
  assert.deepEqual(
    calls.map(([name]) => name),
    ["start_rollback", "start_rollback", "get_bootstrap_state"],
  );
  assert.deepEqual(calls[1][1], {
    id: "demo",
    generation: info.generation,
    confirmation: "choice",
  });
  const handler = source("main.tsx")
    .split("onRollback={async () =>")[1]
    .split("onSave=")[0];
  assert.match(handler, /await refresh\(\)/);
  assert.doesNotMatch(handler, /skipped_tag|bind\(/);
});
