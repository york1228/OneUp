import { test, after } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createServer } from "vite";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { formatLocalPath, isAgentCli, matches } from "../src/state.ts";
import { canCheck, canUseFiles } from "../src/checks.ts";

const server = await createServer({
  configFile: false,
  server: { middlewareMode: true, hmr: false, watch: null },
  optimizeDeps: { noDiscovery: true },
  esbuild: { jsx: "automatic" },
});
after(() => server.close());

const {
  filterSkills,
  safeUpdatableSkills,
  SkillDiffViewer,
  SkillDrawer,
} = await server.ssrLoadModule("/src/SkillsPage.tsx");
const { BackupStorage } = await server.ssrLoadModule("/src/rollback.tsx");
const { computePresencePhase } = await server.ssrLoadModule("/src/overlays.tsx");

const source = (name) =>
  readFileSync(new URL("../src/" + name, import.meta.url), "utf8");

test("Agent CLI rows filter cleanly and bypass GitHub quota limits for npm source", () => {
  const npmCli = {
    binding: {
      id: "cli-1",
      source_kind: "npm",
      npm_package: "@openai/codex",
      package_manager: "npm",
      mode: "SingleBinaryCli",
      verified: true,
    },
    report: { status: "UpdateAvailable", latest: "v0.41.0" },
    check_state: "Checked",
    web_access: "ApiOnly",
  };
  const desktopApp = {
    binding: {
      id: "app-1",
      source_kind: "github",
      mode: "UserInstaller",
      verified: true,
    },
    report: { status: "Current" },
    check_state: "Checked",
    web_access: "Public",
  };

  assert.equal(isAgentCli(npmCli), true);
  assert.equal(isAgentCli(desktopApp), false);
  assert.equal(matches(npmCli, undefined, 6), true);
  assert.equal(matches(desktopApp, undefined, 6), false);
  assert.equal(matches(desktopApp, undefined, 7), true);
  assert.equal(matches(npmCli, undefined, 7), false);

  const exhaustedQuota = {
    remaining: 0,
    limit: 60,
    retry_at: Math.floor(Date.now() / 1000) + 3600,
    web_retry_at: Math.floor(Date.now() / 1000) + 3600,
  };
  const now = Math.floor(Date.now() / 1000);
  assert.equal(canCheck(npmCli, exhaustedQuota, now), true);
  assert.equal(canUseFiles(npmCli, exhaustedQuota, now), true);
});

test("AI Skills filtering and safe batch update strictly exclude locally modified skills", () => {
  const skills = [
    {
      id: "s1",
      name: "clean-skill",
      description: "Clean upstream skill",
      canonical_path: "C:/skills/clean",
      entries: [{ tool_label: "Claude", preset_id: "claude", link_path: "C:/a", is_symlink: false }],
      shared_symlink: false,
      source: { kind: "git", repo_root: "C:/r", subpath: "", remote_url: "", branch: "main", head_commit: "aaa", github_repo: "org/repo" },
      status: "UpdateAvailable",
      local_modified: [],
      changed_files: ["SKILL.md"],
      diff_preview: null,
      diff_truncated: false,
      checked_at: null,
      remote_ref: "bbb",
      remote_version: "bbb",
      summary: "Update",
      skipped_ref: null,
      error: null,
      rollback: null,
    },
    {
      id: "s2",
      name: "edited-skill",
      description: "User tweaked skill",
      canonical_path: "C:/skills/edited",
      entries: [{ tool_label: "Codex", preset_id: "codex", link_path: "C:/b", is_symlink: true }],
      shared_symlink: true,
      source: { kind: "lockfile", lockfile_path: "C:/lock.json", github_repo: "org/repo", git_ref: "main", subpath: "edited", tracked_ref: "111" },
      status: "LocalModified",
      local_modified: ["SKILL.md"],
      changed_files: ["SKILL.md"],
      diff_preview: "-old\n+new",
      diff_truncated: false,
      checked_at: null,
      remote_ref: "222",
      remote_version: "222",
      summary: "Upstream change",
      skipped_ref: null,
      error: null,
      rollback: null,
    },
    {
      id: "s3",
      name: "local-only",
      description: "Personal workflow",
      canonical_path: "C:/skills/local",
      entries: [{ tool_label: "Gemini", preset_id: "gemini", link_path: "C:/c", is_symlink: false }],
      shared_symlink: false,
      source: { kind: "local" },
      status: "Local",
      local_modified: [],
      changed_files: [],
      diff_preview: null,
      diff_truncated: false,
      checked_at: null,
      remote_ref: null,
      remote_version: null,
      summary: null,
      skipped_ref: null,
      error: null,
      rollback: null,
    },
  ];

  assert.deepEqual(
    safeUpdatableSkills(skills).map((s) => s.id),
    ["s1"],
  );
  assert.deepEqual(
    filterSkills(skills, "modified", "all", "").map((s) => s.id),
    ["s2"],
  );
  assert.deepEqual(
    filterSkills(skills, "local", "all", "").map((s) => s.id),
    ["s3"],
  );
  assert.deepEqual(
    filterSkills(skills, "all", "Codex", "").map((s) => s.id),
    ["s2"],
  );
  assert.deepEqual(
    filterSkills(skills, "all", "all", "workflow").map((s) => s.id),
    ["s3"],
  );
});

test("SkillDrawer renders local modification protection, diff preview, and local GitHub binding", () => {
  const modifiedSkill = {
    id: "s-mod",
    name: "MyModSkill",
    description: "Custom rules",
    canonical_path: "C:/skills/mod",
    entries: [{ tool_label: "Claude", preset_id: "claude", link_path: "C:/skills/mod", is_symlink: false }],
    shared_symlink: true,
    source: { kind: "lockfile", lockfile_path: "C:/lock.json", github_repo: "org/repo", git_ref: "main", subpath: "mod", tracked_ref: "111" },
    status: "LocalModified",
    local_modified: ["SKILL.md", "prompt.md"],
    changed_files: ["SKILL.md"],
    diff_preview: "--- a/SKILL.md\n+++ b/SKILL.md\n-old line\n+new line",
    diff_truncated: true,
    checked_at: 1780000000,
    remote_ref: "222",
    remote_version: "222",
    summary: "Upstream tweak",
    skipped_ref: null,
    error: null,
    rollback: {
      from_ref: "111",
      expires_at: Date.now() / 1000 + 86400,
      generation: "gen-1",
      size_bytes: 2048,
    },
  };
  const modHtml = renderToStaticMarkup(
    createElement(SkillDrawer, {
      skill: modifiedSkill,
      disabled: false,
      run: async () => {},
      onClose: () => {},
      onUpdated: async () => {},
    }),
  );
  assert.match(modHtml, /检测到本地修改，已暂停自动覆盖/);
  assert.match(modHtml, /prompt\.md/);
  assert.match(modHtml, /先留备份，再覆盖更新/);
  assert.match(modHtml, /保留本地，跳过此次/);
  assert.match(modHtml, /软链接共享/);
  assert.match(modHtml, /内容较长，已安全截断/);
  assert.match(modHtml, /回退到更新前版本/);

  const diffHtml = renderToStaticMarkup(
    createElement(SkillDiffViewer, { diff: "-del\n+add", truncated: false }),
  );
  assert.match(diffHtml, /skill-diff-line del/);
  assert.match(diffHtml, /skill-diff-line add/);

  const localSkill = {
    ...modifiedSkill,
    id: "s-local",
    source: { kind: "local" },
    status: "Local",
    local_modified: [],
    diff_preview: null,
    rollback: null,
  };
  const localHtml = renderToStaticMarkup(
    createElement(SkillDrawer, {
      skill: localSkill,
      disabled: false,
      run: async () => {},
      onClose: () => {},
      onUpdated: async () => {},
    }),
  );
  assert.match(localHtml, /关联 GitHub 来源/);
  assert.match(localHtml, /保存来源/);
  assert.match(localHtml, /打开技能目录/);
  assert.match(localHtml, /C:\\skills\\mod/);
});

test("formatLocalPath normalizes mixed Windows slashes and verbatim prefixes", () => {
  assert.equal(
    formatLocalPath("C:\\Users\\demo\\.codex/skills\\codex-ppt"),
    "C:\\Users\\demo\\.codex\\skills\\codex-ppt",
  );
  assert.equal(
    formatLocalPath("\\\\?\\C:\\Users\\demo\\.claude/skills\\alpha"),
    "C:\\Users\\demo\\.claude\\skills\\alpha",
  );
  assert.equal(
    formatLocalPath("\\\\?\\UNC\\fileserver\\share/skills\\beta"),
    "\\\\fileserver\\share\\skills\\beta",
  );
  assert.equal(
    formatLocalPath("/home/demo/.codex/skills/codex-ppt"),
    "/home/demo/.codex/skills/codex-ppt",
  );
});

test("drawer presence state machine and styles prevent lockups and pseudo-disabled cards", () => {
  assert.equal(computePresencePhase(true, "closed"), "entering");
  assert.equal(computePresencePhase(true, "entering"), "entering");
  assert.equal(computePresencePhase(true, "open"), "open");
  assert.equal(computePresencePhase(false, "open"), "closing");
  assert.equal(computePresencePhase(false, "entering"), "closing");
  assert.equal(computePresencePhase(false, "closed"), "closed");
  assert.equal(computePresencePhase(true, "closing"), "entering");

  const css = source("style.css");
  assert.match(css, /\.overlay\.slide\.is-closing\s*\{[^}]*pointer-events:\s*none;/);
  assert.match(css, /prefers-reduced-motion:\s*reduce/);
  assert.match(css, /\.install-option\s*\{[^}]*background:\s*var\(--surface\);/);
  assert.match(css, /\.install-option:has\(:disabled\)\s*\{[^}]*opacity:/);
});

test("BackupStorage labels Agent CLI and AI Skill rollbacks and overlays wire npm tab", () => {
  const html = renderToStaticMarkup(
    createElement(BackupStorage, {
      usage: {
        app_count: 2,
        size_bytes: 4096,
        items: [
          {
            app_id: "cli-1",
            app_name: "Codex CLI",
            from_version: "0.39.0",
            to_version: "0.40.0",
            size_bytes: 0,
            expires_at: Date.now() / 1000 + 3600,
            kind: "cli",
          },
          {
            app_id: "skill-1",
            app_name: "MySkill",
            from_version: "更新前",
            to_version: "当前",
            size_bytes: 4096,
            expires_at: Date.now() / 1000 + 3600,
            kind: "skill",
          },
        ],
      },
      clear: () => {},
      onOpenApp: () => {},
    }),
  );
  assert.match(html, /Agent CLI/);
  assert.match(html, /AI Skill/);
  assert.match(source("overlays.tsx"), /npm 包/);
  assert.match(source("overlays.tsx"), /升级日志/);
  assert.match(source("settings.tsx"), /AI Skills 扫描目录/);
  assert.match(source("settings.tsx"), /命令行环境检测/);
});
