import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { api } from "../src/api.ts";
import { isMissingChecksum, packageLabel, waitText } from "../src/checks.ts";
import {
  abnormal,
  ready,
  reason,
  totals,
  checkSummary,
  held,
} from "../src/state.ts";

function row(state) {
  const error = ["Limited", "Deferred", "Failed"].includes(state);
  return {
    check_state: state,
    report: {
      status: error ? "Error" : "UpdateAvailable",
      latest: "v2.0.0",
      matched_asset: "app.exe",
      error: error ? "issue" : null,
    },
  };
}
test("rate limits keep older releases without counting them as updates", () => {
  const stopped = [
    row("Limited"),
    ...Array.from({ length: 8 }, () => row("Deferred")),
  ];
  assert.deepEqual(totals(stopped), {
    checked: 0,
    cached: 0,
    pending: 9,
    failed: 0,
    found: 0,
    updates: 0,
  });
  assert.equal(checkSummary(stopped), "更新情况尚未确认，9 款未检查");
  assert.ok(stopped.every(held));
  assert.ok(!stopped.some((r) => abnormal(r)));
  const hint = { ...row("Checked"), version_only: true };
  assert.equal(ready(hint), false);
  assert.equal(totals([hint]).found, 1);
  assert.equal(totals([hint]).updates, 0);
  assert.ok(!stopped.some(ready));
  const partial = ["Checked", "Cached", "Failed", "Deferred"].map(row);
  assert.deepEqual(totals(partial), {
    checked: 1,
    cached: 1,
    pending: 1,
    failed: 1,
    updates: 2,
    found: 2,
  });
  assert.equal(held(partial[2]), false);
  assert.doesNotMatch(checkSummary([row("Failed")]), /最新|0 项/);
  assert.match(reason("缺少 SHA-256 校验信息，请手动核对发布页"), /手动核对/);
});
test("countdown expires without starting an automatic retry", () => {
  assert.equal(waitText(63), "1 分 3 秒后可重试");
  assert.equal(waitText(0.2), "1 秒后可重试");
  assert.equal(waitText(-1), "现在可以重试");
});
test("manual force refresh preserves the requested scope", async (t) => {
  const calls = [];
  globalThis.window = {
    __TAURI_INTERNALS__: {
      invoke: (cmd, args) => {
        calls.push([cmd, args]);
        return Promise.resolve();
      },
    },
  };
  t.after(() => delete globalThis.window);
  await api.check("one", true);
  await api.check(undefined, true);
  assert.deepEqual(calls, [
    ["check_app_update", { id: "one", force: true }],
    ["check_updates", { force: true }],
  ]);
  const read = (file) =>
    readFileSync(new URL("../src/" + file, import.meta.url), "utf8");
  assert.doesNotMatch(read("main.tsx"), /整点自动恢复|className="quota"/);
  assert.match(read("settings.tsx"), /最近一次 API 请求后剩余/);
  assert.match(read("overlays.tsx"), /上次成功检查/);
});

test("missing checksums soften copy while real mismatches stay errors and Current shows 最新版", () => {
  const base = {
    binding: { verified: true },
    version_only: false,
    check_state: "Checked",
    report: {
      status: "UpdateAvailable",
      latest: "v2.0.0",
      matched_asset: "app.exe",
      error: null,
    },
  };
  const missing = {
    ...base,
    report: {
      ...base.report,
      error: "作者未提供 SHA-256 校验信息，请前往发布页手动更新",
    },
  };
  const mismatch = {
    ...base,
    report: {
      ...base.report,
      error: "安装包摘要格式异常，请手动核对发布页",
    },
  };
  const current = {
    ...base,
    version_only: true,
    report: { ...base.report, status: "Current", latest: "v1.0.0" },
  };
  assert.equal(isMissingChecksum(missing.report.error), true);
  assert.equal(isMissingChecksum(mismatch.report.error), false);
  assert.equal(packageLabel(missing, false, false), "需手动更新");
  assert.equal(packageLabel(mismatch, false, false), "校验信息异常");
  assert.equal(packageLabel(current, false, false), "最新版");
  assert.equal(reason(missing.report.error), missing.report.error);
});
