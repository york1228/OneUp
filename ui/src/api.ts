import { invoke, isTauri } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { open, save, confirm } from "@tauri-apps/plugin-dialog";

export type SourceKind = "github" | "npm";
export type Mode =
  "UserInstaller" | "SystemInstaller" | "Portable" | "SingleBinaryCli";
export type Status =
  | "Scanned"
  | "UpdateAvailable"
  | "Current"
  | "Ahead"
  | "Skipped"
  | "NoRelease"
  | "NoMatchingAsset"
  | "UnknownVersion"
  | "Error"
  | "NeedsConfirmation";
export type Report = {
  app: {
    name: string;
    executable: string;
    mode: Mode;
    updater_hints: string[];
  };
  local: { normalized: string; source: string } | null;
  repository: string | null;
  latest: string | null;
  matched_asset: string | null;
  status: Status;
  error: string | null;
  evidence: { source: string; detail: string }[];
};
export type Binding = {
  name: string;
  repository: string;
  path: string;
  mode: Mode;
  asset_pattern: string | null;
  include_prerelease: boolean;
  skipped_tag: string | null;
};
export type Row = {
  web_access: "ApiOnly" | "Unconfirmed" | "Disabled" | "Public";
  version_only: boolean;
  reviewed_digest: string | null;
  reviewed_manifest: [string, string | null] | null;
  checked_at: number | null;
  check_state:
    "Unchecked" | "Checked" | "Cached" | "Failed" | "Limited" | "Deferred";
  binding: Omit<Binding, "path"> & {
    id: string;
    watch?: {
      seen_version: string;
      latest_version: string;
      release_notes: string;
      release_url: string;
      repo_icon: string;
    };
    verified: boolean;
    executable: string;
    install_path: string;
    last_known_version: string | null;
    asset_rule: object | null;
    source_kind?: SourceKind;
    npm_package?: string | null;
    package_manager?: "npm" | "pnpm" | "bun" | string | null;
    cli_command?: string | null;
  };
  report: Report;
  notes: string | null;
  sources: string[];
  last_failure: ["Failed" | "RolledBack", string] | null;
};
export type Candidate = { report: Report };
export type Detail = {
  row: Row;
  rollback: RollbackInfo | null;
  history: {
    from_version: string | null;
    to_version: string;
    asset_name: string;
    checksum_status: string;
    outcome:
      "PlanChanged" | "Succeeded" | "RolledBack" | "ManualRollback" | "Failed";
    message: string;
    finished_at: number;
  }[];
};
export type RollbackInfo = {
  from_version: string;
  expires_at: number;
  generation: string;
};
export type RollbackResult =
  | { status: "Completed"; version: string }
  | { status: "ConfirmUninstall"; installer: string; confirmation: string }
  | { status: "Interrupted"; installer: string; reason: string };
export type RollbackBackupItem = {
  app_id: string;
  app_name: string;
  from_version: string;
  to_version: string;
  size_bytes: number;
  expires_at: number;
  kind?: "app" | "cli" | "skill" | string;
};
export type RollbackUsage = {
  app_count: number;
  size_bytes: number;
  items?: RollbackBackupItem[];
};
export type ChecksumState =
  "OfficialDigest" | "ManifestMatched" | "Missing" | "Ambiguous";
export type InstallCandidate = {
  name: string;
  mode: Mode;
  recommended: boolean;
  label: string;
  arch: string;
  checksum: ChecksumState;
  checksum_note: string;
  digest: string | null;
  checksum_candidates: [string, string | null][];
};
export type LocalInstallState =
  | { status: "NotInstalled" }
  | {
      status: "UpToDate";
      app_id: string;
      name: string;
      local_version: string;
      verified: boolean;
    }
  | {
      status: "UpdateAvailable";
      app_id: string;
      name: string;
      local_version: string;
      latest_version: string;
      verified: boolean;
    }
  | {
      status: "Ahead";
      app_id: string;
      name: string;
      local_version: string;
      latest_version: string;
      verified: boolean;
    }
  | {
      status: "InstalledUnknownVersion";
      app_id: string;
      name: string;
      verified: boolean;
    };
export type GitHubInstallPreview = {
  repository: string;
  repo_name: string;
  tag_name: string;
  release_url: string;
  published_at: string | null;
  release_notes: string;
  default_install_dir: string;
  suggested_dir: string | null;
  watching: boolean;
  local_state: LocalInstallState;
  candidates: InstallCandidate[];
  used_web_fallback: boolean;
};
export type InstallRequest = {
  url: string;
  asset_name: string;
  mode: Mode;
  install_dir: string | null;
  installer_mode: Settings["installer_mode"];
  display_name: string | null;
};
export type InstallResult = {
  app_id: string;
  name: string;
  version: string;
  executable: string;
  mode: Mode;
  registered: boolean;
  message: string;
  cleaned_bytes: number;
};
export type Quota = {
  remaining: number | null;
  limit: number | null;
  reset?: number | null;
  retry_at?: number | null;
  secondary?: boolean;
  web_retry_at?: number | null;
};
export type CacheStatus = {
  path: string;
  is_custom: boolean;
  auto_clean: boolean;
  size_bytes: number;
  file_count: number;
};
export type AuthKind = "OAuth" | "Pat";
export type DeviceCode = {
  device_code: string;
  user_code: string;
  verification_uri: string;
  expires_in: number;
  interval: number;
};
export type PollResult =
  | { status: "Pending" }
  | { status: "SlowDown"; interval: number }
  | { status: "Denied" }
  | { status: "Expired" }
  | { status: "Authorized"; login: string | null; quota: Quota };
export type Settings = {
  last_seen_app_version?: string | null;
  onboarding_seen?: boolean;
  installer_mode: "Silent" | "Interactive";
  default_install_dir?: string | null;
  download_cache_dir: string | null;
  auto_clean_downloads: boolean;
  scan_roots: string[];
  exclude_patterns: string[];
  proxy: "System" | "Direct" | { Custom: string };
  skill_presets_disabled?: string[];
  skill_custom_dirs?: string[];
};
export type NpmInspectPreview = {
  package: string;
  display_name: string;
  version: string;
  integrity: string | null;
  description: string | null;
  homepage: string | null;
  repository_github: string | null;
  available_managers: string[];
  already_tracked_id: string | null;
};
export type NpmUpgradeResult = {
  app_id: string;
  from_version: string | null;
  to_version: string;
  logs: string[];
  rollback_available: boolean;
};
export type NpmLogEvent = {
  id: string;
  line: string;
};
export type CliEnvItem = {
  name: string;
  available: boolean;
  version: string | null;
  path: string | null;
};
export type SkillPresetDir = {
  id: string;
  label: string;
  path: string;
  exists: boolean;
  enabled: boolean;
};
export type SkillEntry = {
  tool_label: string;
  preset_id: string | null;
  link_path: string;
  is_symlink: boolean;
};
export type SkillSource =
  | {
      kind: "git";
      repo_root: string;
      subpath: string;
      remote_url: string;
      branch: string;
      head_commit: string | null;
      github_repo: string | null;
    }
  | {
      kind: "lockfile";
      lockfile_path: string;
      github_repo: string;
      git_ref: string;
      subpath: string;
      tracked_ref: string | null;
    }
  | {
      kind: "manual_github";
      github_repo: string;
      git_ref: string;
      subpath: string;
      tracked_ref: string | null;
    }
  | { kind: "local" };
export type SkillStatus =
  | "Local"
  | "UpToDate"
  | "UpdateAvailable"
  | "LocalModified"
  | "Skipped"
  | "Error";
export type SkillRollbackInfo = {
  from_ref: string | null;
  expires_at: number;
  generation: string;
  size_bytes: number;
};
export type SkillView = {
  id: string;
  name: string;
  description: string;
  canonical_path: string;
  entries: SkillEntry[];
  shared_symlink: boolean;
  source: SkillSource;
  status: SkillStatus;
  checked_at: number | null;
  remote_ref: string | null;
  remote_version: string | null;
  summary: string | null;
  changed_files: string[];
  diff_preview: string | null;
  diff_truncated: boolean;
  local_modified: string[];
  skipped_ref: string | null;
  error: string | null;
  rollback: SkillRollbackInfo | null;
};
export type SkillScanResult = {
  skills: SkillView[];
  discovered_roots: SkillPresetDir[];
};
export type SkillUpdateResult = {
  skill_id: string;
  name: string;
  updated: boolean;
  message: string;
  rollback_available: boolean;
};
export type Bootstrap = {
  quota?: Quota;
  apps: Row[];
  settings: Settings;
  ignored: string[];
  token_saved: boolean;
  auth_kind?: AuthKind | null;
  github_login?: string | null;
  oauth_available?: boolean;
};
type Response<T> = { items: T[]; quota: Quota };
type Target = {
  id: string;
  repository: string;
  tag: string;
  asset: string;
  reviewed_digest: string | null;
  reviewed_manifest: [string, string | null] | null;
};
export type Progress = {
  id: string;
  stage:
    | "PlanChanged"
    | "Queued"
    | "Downloading"
    | "VerifyingChecksum"
    | "StoppingProcess"
    | "BackingUp"
    | "Installing"
    | "VerifyingInstall"
    | "CleaningUp"
    | "Completed"
    | "RolledBack"
    | "Failed";
  downloaded_bytes?: number;
  total_bytes?: number | null;
  reason?: string;
  new_version?: string;
  old_tag?: string;
  old_asset?: string;
  new_tag?: string;
  new_asset?: string | null;
  auto_clean?: boolean;
  cleaned_bytes?: number;
  warning?: string | null;
};
export const active = (e?: Progress) =>
  !!e &&
  !["PlanChanged", "Failed", "RolledBack", "Completed"].includes(e.stage);
export function fields(row: Row): Binding {
  const b = row.binding;
  return {
    name: b.name,
    repository: b.repository,
    path: b.executable,
    mode: b.mode,
    asset_pattern: b.asset_pattern,
    include_prerelease: b.include_prerelease,
    skipped_tag: b.skipped_tag,
  };
}
const json = [{ name: "OneUp 配置", extensions: ["json"] }];
export type SelfUpdate = {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  release_notes: string;
  release_url: string;
  asset_name: string | null;
  download_url: string | null;
  checksum_url: string | null;
};
export const api = {
  windowTheme: async (theme: "light" | "dark", system: boolean) => {
    if (!isTauri()) return;
    // Native decoration is best-effort, even if a window is closing.
    return invoke<"light" | "dark">("set_window_theme", {
      theme,
      system,
    }).catch(() => undefined);
  },
  icon: (id: string) => invoke<string | null>("get_app_icon", { id }),
  checkSelf: () => invoke<SelfUpdate>("check_self_update"),
  installSelf: (version: string) =>
    invoke<void>("install_self_update", { version }),
  boot: () => invoke<Bootstrap>("get_bootstrap_state"),
  list: () => invoke<Row[]>("list_managed_apps"),
  detail: (id: string) => invoke<Detail>("get_app_detail", { id }),
  rollback: (id: string, generation: string, confirmation: string | null) =>
    invoke<RollbackResult>("start_rollback", { id, generation, confirmation }),
  rollbackUsage: () => invoke<RollbackUsage>("rollback_usage"),
  clearRollbacks: () => invoke<void>("clear_rollback_backups"),
  scan: () => invoke<Response<Candidate>>("scan_local_apps"),
  review: (ids: string[]) => invoke<Response<Row>>("review_packages", { ids }),
  publicWeb: (repositories: string[], enabled: boolean) =>
    invoke<void>("set_public_web", { repositories, enabled }),
  verify: (ids: string[]) => invoke<void>("verify_apps", { ids }),
  ignore: (path: string, restore = false) =>
    invoke<void>(restore ? "unignore_app" : "ignore_app", { path }),
  detect: (path: string) =>
    invoke<[string, Mode]>("detect_installation", { path }),
  bind: (binding: Binding, id?: string) =>
    invoke<string>(id ? "update_app_config" : "add_manual_app", {
      id,
      binding,
    }),
  subscribe: (url: string, notes: string) =>
    invoke<string>("subscribe_release", { url, notes }),
  markSeen: (id: string) => invoke<void>("mark_watch_seen", { id }),
  inspectGitHub: (url: string) =>
    invoke<GitHubInstallPreview>("inspect_github_install", { url }),
  installFromGitHub: (request: InstallRequest) =>
    invoke<InstallResult>("install_from_github_release", { request }),
  remove: (id: string) => invoke<boolean>("remove_managed_app", { id }),
  check: (id?: string, force = false) =>
    id === undefined
      ? invoke<Response<Row>>("check_updates", force ? { force } : {})
      : invoke<Response<Row>>(
          "check_app_update",
          force ? { id, force } : { id },
        ),
  quota: () => invoke<Quota>("github_quota"),
  start: (targets: Target[]) =>
    targets.length === 1
      ? invoke<Progress[]>("start_update", { target: targets[0] })
      : invoke<Progress[]>("start_batch_update", { targets }),
  settings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  token: (token: string) => invoke<void>("save_github_token", { token }),
  clear: () => invoke<void>("clear_github_token"),
  oauthAvailable: () => invoke<boolean>("github_oauth_available"),
  startDeviceFlow: () => invoke<DeviceCode>("start_github_device_flow"),
  pollDeviceFlow: (deviceCode: string, interval: number) =>
    invoke<PollResult>("poll_github_device_flow", { deviceCode, interval }),
  test: () => invoke<Quota>("test_github_connection"),
  cache: () => invoke<CacheStatus>("get_download_cache_status"),
  saveCache: (dir: string | null, autoClean: boolean) =>
    invoke<CacheStatus>("save_download_cache_settings", { dir, autoClean }),
  cleanCache: () =>
    invoke<{ cleaned_bytes: number; status: CacheStatus }>(
      "clean_download_cache_now",
    ),
  openCache: () => invoke<void>("open_download_cache_dir"),
  inspectNpm: (input: string) =>
    invoke<NpmInspectPreview>("inspect_npm_package", { input }),
  addNpm: (input: string, manager: string | null, watchOnly: boolean) =>
    invoke<string>("add_npm_package", { input, manager, watchOnly }),
  upgradeNpm: (id: string, targetVersion: string) =>
    invoke<NpmUpgradeResult>("upgrade_npm_cli", { id, targetVersion }),
  rollbackNpm: (id: string, generation: string) =>
    invoke<string>("rollback_npm_cli", { id, generation }),
  cliEnvStatus: () => invoke<CliEnvItem[]>("cli_env_status"),
  skillPresets: () => invoke<SkillPresetDir[]>("list_skill_presets"),
  scanSkills: () => invoke<SkillScanResult>("scan_skills"),
  listSkills: () => invoke<SkillView[]>("list_skills"),
  checkSkills: () => invoke<SkillView[]>("check_skills"),
  checkSkill: (id: string) => invoke<SkillView>("check_skill", { id }),
  updateSkill: (id: string, forceWithBackup: boolean) =>
    invoke<SkillUpdateResult>("update_skill", { id, forceWithBackup }),
  updateAllSafeSkills: () =>
    invoke<SkillUpdateResult[]>("update_all_safe_skills"),
  skipSkillUpdate: (id: string, remoteRef: string) =>
    invoke<SkillView>("skip_skill_update", { id, remoteRef }),
  bindSkillGithub: (id: string, url: string) =>
    invoke<SkillView>("bind_skill_github", { id, url }),
  rollbackSkill: (id: string, generation: string) =>
    invoke<SkillView>("rollback_skill", { id, generation }),
  explorer: (
    location: "install" | "data" | "logs" | "rollback" | "skill",
    id?: string,
  ) => invoke<void>("open_path_in_explorer", { location, id: id ?? null }),
  pick: (directory: boolean) =>
    open({
      directory,
      multiple: false,
      filters: directory
        ? undefined
        : [{ name: "Windows 程序", extensions: ["exe"] }],
    }),
  export: async () => {
    const path = await save({ defaultPath: "OneUp.json", filters: json });
    if (path) await invoke("export_config_file", { path });
    return !!path;
  },
  import: async () => {
    const path = await open({ filters: json, multiple: false });
    if (
      !path ||
      !(await confirm(
        "导入将合并软件列表并替换设置，包括更新来源、安装和下载目录。请只导入可信文件。",
        { title: "导入配置", kind: "warning" },
      ))
    )
      return false;
    await invoke("import_config_file", { path });
    return true;
  },
  external: async (href: string) => {
    const u = new URL(href);
    if (u.protocol !== "https:" || u.username || u.password)
      throw Error("仅支持安全的 HTTPS 链接");
    await openUrl(u.href);
  },
};
export type Run = (
  label: string,
  fn: () => Promise<string | void>,
) => Promise<void>;
