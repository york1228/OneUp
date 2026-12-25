import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { matches, ready, lastEvent, summary } from "../src/state.ts";
import { sections, filters } from "../src/zh.ts";

const row = {
  binding: { id: "a", verified: false },
  report: { status: "UpdateAvailable", latest: "v2", matched_asset: "a.zip" },
};

test("review and availability can overlap without hiding update errors", () => {
  assert.deepEqual(sections, ["我的软件", "AI Skills", "设置"]);
  assert.deepEqual(filters, [
    "全部",
    "可更新",
    "待核对",
    "已最新",
    "异常",
    "仅关注",
    "Agent & CLI",
    "桌面软件",
  ]);
  assert.ok(
    ready(row) && matches(row, undefined, 1) && matches(row, undefined, 2),
  );
  for (const stage of ["Failed", "RolledBack"]) {
    const event = { id: "a", stage, reason: "安装包损坏" };
    const saved = { ...row, last_failure: [stage, event.reason] };
    assert.equal([row].filter((r) => matches(r, event, 4)).length, 1);
    assert.ok(matches(saved, undefined, 4));
    assert.deepEqual(lastEvent(saved), event);
    assert.match(summary([event]), /安装包损坏/);
    assert.equal(matches(saved, { stage: "Completed" }, 4), false);
  }
  assert.ok(
    matches(
      { ...row, report: { status: "Error", error: "连接失败" } },
      undefined,
      4,
    ),
  );
  assert.equal(matches(row, { stage: "PlanChanged" }, 4), false);
});

test("plan changes prompt for consent and completion reports actual space", () => {
  assert.match(
    summary([{ stage: "PlanChanged", reason: "v1 → v2，请再次确认" }]),
    /v1 → v2/,
  );
  assert.match(
    summary([{ stage: "Completed", auto_clean: true, cleaned_bytes: 1250000 }]),
    /释放 1.3 MB/,
  );
  assert.match(
    summary([{ stage: "Completed", auto_clean: false, cleaned_bytes: 0 }]),
    /保留/,
  );
});

test("the desktop copy stays plain", () => {
  const root = new URL("../src/", import.meta.url);
  for (const file of readdirSync(root, { recursive: true }).filter((f) =>
    /\.tsx?$/.test(f),
  )) {
    const copy = readFileSync(new URL(file, root), "utf8");
    assert.doesNotMatch(
      copy,
      /\u7eb3\u7ba1|[\u9ad8\u4f4e]\u7f6e\u4fe1\u5ea6|\u4e8c\u8fdb\u5236\u6307\u7eb9|\u6ce8\u518c\u8868\u76f4\u51fa|\u9a8c\u771f|\u53d1\u73b0\u4e0e\u5f85\u786e\u8ba4/,
      file,
    );
  }
});
