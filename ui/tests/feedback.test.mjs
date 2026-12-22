import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { countdown } from "../src/toast.ts";
import { summary } from "../src/state.ts";

const root = new URL("../src/", import.meta.url);
const source = (file) => readFileSync(new URL(file, root), "utf8");
const app = source("main.tsx");

test("active stages use a custom bar with an animated unknown size", () => {
  for (const file of readdirSync(root).filter((file) => file.endsWith(".tsx")))
    assert.doesNotMatch(source(file), /<progress\b/);
  assert.match(app, /role="progressbar"/);
  assert.match(app, /pct == null \? " shimmer"/);
  assert.match(source("style.css"), /@keyframes shimmer/);
});

test("ignored tab uses the ignored count and restore shares the undo command", () => {
  assert.match(
    app,
    /!!data\.ignored\.length && \([\s\S]*?filter\(ignoredTab\)[\s\S]*?已忽略 <span>\(\{data\.ignored\.length\}\)/,
  );
  assert.match(app, /ignored\.map[\s\S]*?restore\(path\)[\s\S]*?恢复/);
  assert.match(app, /restore\(item\.undoPath!\)/);
  assert.match(app, /await api\.ignore\(path, true\)/);
});

test("every software row button stops bubbling and only the chevron selects", () => {
  const row = app.slice(app.indexOf("<article"), app.indexOf("</article>"));
  const buttons = [...row.matchAll(/<button\b[\s\S]*?<\/button>/g)];
  assert.ok(buttons.length >= 5);
  for (const [button] of buttons) {
    assert.match(button, /onClick=\{\(e\) => \{\s*e\.stopPropagation\(\)/);
    if (!button.includes("ChevronRight"))
      assert.doesNotMatch(button, /select\(/);
  }
  assert.doesNotMatch(row, /改绑|editRow/);
});

test("toast timeout pauses on hover and keeps its remaining duration", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const expired = [];
  const success = countdown(false, () => expired.push("success"));
  countdown(true, () => expired.push("warning"));
  t.mock.timers.tick(1000);
  success.pause();
  t.mock.timers.tick(3000);
  success.resume();
  t.mock.timers.tick(1499);
  assert.deepEqual(expired, []);
  t.mock.timers.tick(1);
  assert.deepEqual(expired, ["success"]);
  t.mock.timers.tick(500);
  assert.deepEqual(expired, ["success", "warning"]);
  assert.match(
    summary([{ stage: "Completed", new_version: "v2.0" }], "Demo"),
    /Demo 已更新至 v2.0/,
  );
});
