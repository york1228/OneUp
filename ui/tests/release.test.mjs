import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { api } from "../src/api.ts";
import { selection, ready } from "../src/state.ts";
import { enqueue } from "../src/toast.ts";
import {
  shouldShowNotes,
  shouldShowOnboarding,
  highlights,
} from "../src/releaseNotes.ts";
const read = (file) => readFileSync(new URL(file, import.meta.url), "utf8");
const app = read("../src/main.tsx");
test("drawer checks only the opened id through a dedicated IPC command", async (t) => {
  const calls = [];
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: (command, payload) => {
        calls.push([command, payload]);
        return Promise.resolve();
      },
    },
  };
  t.after(() => delete globalThis.window);
  assert.match(
    app,
    /onCheck=\{\(\) => check\((?:drawer|appDrawerState\.item!\.binding\.id)\)\}/,
  );
  assert.match(app, /await api.check\(id\)/);
  await api.check("only-this-id");
  assert.deepEqual(calls, [["check_app_update", { id: "only-this-id" }]]);
});
test("selection keeps update and verification counts independent", () => {
  const rows = ["a", "b", "c"].map((id) => ({
    binding: { id, verified: id === "b" },
    report: {
      status: id === "c" ? "Current" : "UpdateAvailable",
      matched_asset: "tool.zip",
      latest: "v2",
    },
  }));
  const updates = rows.filter(ready);
  assert.deepEqual(selection(rows, [], updates).targets, updates);
  const s = selection(rows, ["b", "c"], updates);
  assert.deepEqual(s.targets, [rows[1]]);
  assert.deepEqual(s.unverified, [rows[2]]);
  assert.deepEqual(selection(rows, ["c"], updates).targets, []);
  assert.match(app, /更新已选[\s\S]*?targets.length/);
  assert.match(app, /批量确认来源 .*unverified.length/);
  const row = app.slice(app.indexOf("<article"), app.indexOf("</article>"));
  assert.match(row, /<input[^]*?stopPropagation\(\)/);
  assert.match(
    row,
    /className="actions"[^]*?verify\(\[r\]\)[^]*?ignore\(b.executable, b.name\)[^]*?ChevronRight/,
  );
  assert.doesNotMatch(row, /className="review"/);
});
test("notifications combine confirmations, replace duplicates and cap stack", () => {
  const item = (text, count) => ({ text, count, warning: false });
  const stack = enqueue(
    [],
    [item("已确认 A", 1), item("已确认 B", 1), item("完成"), item("完成")],
  );
  assert.deepEqual(
    stack.map((t) => t.text),
    ["已确认 2 款软件", "完成"],
  );
  assert.equal(enqueue(stack, [item("其他")]).length, 2);
  assert.equal(
    enqueue(
      [],
      ["a", "b"].map((undoPath) => ({
        ...item("已忽略 " + undoPath),
        undoPath,
      })),
    )[0].undoPath,
    "b",
  );
});
test("release highlights match the GitHub notes and skip empty onboarding or acknowledged versions", () => {
  const { version } = JSON.parse(read("../package.json"));
  assert.equal(shouldShowNotes(null, version, 0), false);
  assert.equal(shouldShowNotes("0.1.2", version, 0), true);
  assert.equal(shouldShowNotes(undefined, version, 1), true);
  assert.equal(shouldShowNotes(version, version, 1), false);
  assert.deepEqual(
    read(`../../docs/releases/v${version}.md`)
      .split(/\r?\n/)
      .filter((line) => line.startsWith("- "))
      .map((line) => line.slice(2)),
    highlights,
  );
  assert.match(app, /last_seen_app_version: version/);
  assert.match(app, /我知道了/);
});

test("onboarding auto-shows only on fresh installs without stacking on upgrades", () => {
  assert.equal(shouldShowOnboarding(false, null, 0), true);
  assert.equal(shouldShowOnboarding(undefined, undefined, 0), true);
  assert.equal(shouldShowOnboarding(true, null, 0), false);
  assert.equal(shouldShowOnboarding(false, "0.2.1", 0), false);
  assert.equal(shouldShowOnboarding(false, null, 3), false);
  assert.equal(shouldShowOnboarding(false, "0.2.1", 3), false);
});
