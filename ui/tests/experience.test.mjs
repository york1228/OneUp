import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { DownloadRates } from "../src/speed.ts";
import { matches, ready, selection } from "../src/state.ts";
const source = (name) =>
  readFileSync(new URL("../src/" + name, import.meta.url), "utf8");
test("equal BatteryHub versions remain reviewable without an update count or arrow", () => {
  const row = {
    binding: { id: "battery", verified: false },
    report: {
      local: { normalized: "1.1.4" },
      latest: "v1.1.4",
      matched_asset: "BatteryHub.exe",
      status: "Current",
    },
  };
  assert.equal(ready(row), false);
  assert.deepEqual(
    [1, 2, 3].map((tab) => matches(row, undefined, tab)),
    [false, true, true],
  );
  const result = selection([row], ["battery"], []);
  assert.deepEqual(result.targets, []);
  assert.deepEqual(result.unverified, [row]);
  assert.match(source("main.tsx"), /ready\(r\) && \(\s*<>\s*<ArrowRight/);
});
test("independent download rates smooth spikes, stall, resume and reset without totals", () => {
  const meter = new DownloadRates();
  const feed = (id, bytes, time) =>
    meter.observe(
      {
        stage: "Downloading",
        id,
        downloaded_bytes: bytes,
        total_bytes: id === "a" ? 10000000 : null,
      },
      time,
    );
  feed("a", 0, 0);
  feed("b", 0, 0);
  feed("a", 1000000, 400);
  feed("b", 64000, 400);
  assert.deepEqual(meter.sample(400), {});
  assert.deepEqual(meter.sample(500), { a: "2.0 MB/s", b: "128 KB/s" });
  feed("a", 3000000, 1000);
  assert.equal(meter.sample(1000).a, "2.8 MB/s");
  meter.observe({ id: "a", stage: "VerifyingChecksum" }, 1100);
  assert.deepEqual(meter.sample(2500), { b: "0 KB/s" });
  feed("b", 128000, 3000);
  assert.equal(meter.sample(3000).b, "128 KB/s");
  feed("b", 0, 3100);
  assert.deepEqual(meter.sample(3200), {});
  meter.observe({ id: "b", stage: "Failed" }, 3400);
  assert.deepEqual(meter.sample(6000), {});
});
test("installation preferences share the persisted installer mode", () => {
  const page = source("settings.tsx");
  assert.match(page, /type="radio"/);
  assert.match(page, /checked=\{s.installer_mode === mode\}/);
  assert.match(page, /save\(\{ installer_mode: mode \}\)/);
  assert.match(
    source("main.tsx"),
    /className="install-pref"[^]*?data.settings.installer_mode[^]*?className="theme"/,
  );
});
