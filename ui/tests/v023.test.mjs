import { test, after } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "vite";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  formatPublishDate,
  isChecksumVerified,
  parseGitHubLink,
} from "../src/githubInstall.ts";

const server = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
  esbuild: { jsx: "automatic" },
});
after(() => server.close());

const { BackupStorage } = await server.ssrLoadModule("/src/rollback.tsx");
const { OnboardingModal } = await server.ssrLoadModule("/src/onboarding.tsx");

test("drawer distinguishes manual rollback from automatic recovery and upgrades", async () => {
  const { HistoryEntry } = await server.ssrLoadModule("/src/overlays.tsx");
  const h = {
    from_version: "v1.1.5",
    to_version: "1.1.4",
    finished_at: 1780000000,
    message: "已重新安装旧版",
    asset_name: "BatteryHub-1.1.4.exe",
    checksum_status: "Verified",
  };
  const render = (outcome) =>
    renderToStaticMarkup(createElement(HistoryEntry, { h: { ...h, outcome } }));
  const html = render("ManualRollback");
  assert.ok(html.includes("v1.1.5 → 1.1.4"));
  assert.ok(html.includes('<em class="rollback-badge">已回退</em>'));
  assert.ok(html.includes(new Date(h.finished_at * 1000).toLocaleString("zh-CN")));
  assert.ok(html.includes("已重新安装旧版 · BatteryHub-1.1.4.exe"));
  assert.doesNotMatch(html, /失败|技术详情/);
  assert.match(render("RolledBack"), /已恢复原版本/);
  assert.ok(render("Succeeded").includes("<em>成功</em>"));
  assert.ok(render("Failed").includes("<em>失败</em>"));
});

const source = (name) =>
  readFileSync(new URL("../src/" + name, import.meta.url), "utf8");

test("parseGitHubLink handles repo URLs, release URLs, bare owner/repo, and rejects invalid inputs", () => {
  assert.deepEqual(parseGitHubLink("owner/repo"), {
    repository: "owner/repo",
    tag: null,
    normalizedUrl: "https://github.com/owner/repo",
  });
  assert.equal(
    parseGitHubLink("https://github.com/york1228/OneUp/releases")?.repository,
    "york1228/OneUp",
  );
  assert.deepEqual(
    parseGitHubLink("https://github.com/york1228/OneUp/releases/tag/v0.2.2?foo=1#bar"),
    {
      repository: "york1228/OneUp",
      tag: "v0.2.2",
      normalizedUrl: "https://github.com/york1228/OneUp/releases/tag/v0.2.2",
    },
  );
  for (const invalid of [
    "",
    "onlyowner",
    "https://evil.com/owner/repo",
    "https://user@github.com/owner/repo",
    "https://github.com/owner/repo/releases/tag/..",
    "https://github.com/owner/repo/pulls",
  ]) {
    assert.equal(parseGitHubLink(invalid), null, `expected null for ${invalid}`);
  }
  assert.equal(isChecksumVerified("OfficialDigest"), true);
  assert.equal(isChecksumVerified("ManifestMatched"), true);
  assert.equal(isChecksumVerified("Missing"), false);
  assert.equal(isChecksumVerified("Ambiguous"), false);
  assert.ok(formatPublishDate("2026-01-15T12:00:00Z").includes("2026"));
  assert.equal(formatPublishDate(null), "");
});

test("sidebar guide, onboarding scan CTA, and empty-state buttons are wired", () => {
  const main = source("main.tsx");
  assert.match(main, /className="sidebar-guide ghost"[\s\S]*?使用引导/);
  assert.match(main, /扫描本机软件/);
  assert.match(main, /粘贴 GitHub 链接安装/);

  const html = renderToStaticMarkup(
    createElement(OnboardingModal, {
      appCount: 0,
      onScanNow: () => {},
      onClose: () => {},
      onJumpToken: () => {},
      onAuthorized: () => {},
    }),
  );
  assert.match(html, /立即扫描本机/);
});

test("settings backup card explains space management and links directly to app drawer", () => {
  const html = renderToStaticMarkup(
    createElement(BackupStorage, {
      usage: {
        app_count: 1,
        size_bytes: 5400000,
        items: [
          {
            app_id: "app-1",
            app_name: "DemoApp",
            from_version: "1.0.0",
            to_version: "1.1.0",
            size_bytes: 5400000,
            expires_at: Date.now() / 1000 + 3600,
          },
        ],
      },
      clear: () => {},
      onOpenApp: () => {},
    }),
  );
  assert.match(html, /这里用于查看和管理备份占用的磁盘空间/);
  assert.match(html, /DemoApp/);
  assert.match(html, /可回退至 v1\.0\.0/);
  assert.match(html, /前往回退 →/);

  assert.match(
    source("overlays.tsx"),
    /版本回退：暂无可回退记录（经 OneUp 更新后自动保留 14 天）/,
  );
});
