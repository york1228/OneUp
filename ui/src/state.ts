import type { Row, Progress } from "./api";

export const discovered = (row: Row) =>
  row.report.status === "UpdateAvailable" &&
  !!row.report.latest &&
  !["Deferred", "Limited", "Unchecked", "Failed"].includes(row.check_state);
export const ready = (row: Row) =>
  !row.binding?.watch &&
  !row.version_only &&
  !row.report.error &&
  discovered(row) &&
  !!row.report.matched_asset;

export function lastEvent(row: Row, live?: Progress): Progress | undefined {
  if (live) return live;
  const last = row.last_failure;
  return last
    ? { id: row.binding.id, stage: last[0], reason: last[1] }
    : undefined;
}
export const failed = (e?: Progress) =>
  e?.stage === "Failed" || e?.stage === "RolledBack";
export function abnormal(row: Row, event?: Progress) {
  return (
    failed(lastEvent(row, event)) ||
    (!["Deferred", "Limited", "Unchecked"].includes(row.check_state) &&
      (!!row.report.error ||
        [
          "Error",
          "NoRelease",
          "NoMatchingAsset",
          "UnknownVersion",
          "NeedsConfirmation",
        ].includes(row.report.status)))
  );
}
export function formatLocalPath(path: string): string {
  if (!path) return "";
  const stripped = path
    .replace(/^\\\\\?\\UNC\\/i, "\\\\")
    .replace(/^\\\\\?\\/, "");
  if (/^[a-zA-Z]:[\\/]/.test(stripped) || stripped.startsWith("\\\\")) {
    return stripped.replace(/\//g, "\\");
  }
  return stripped;
}

export const isAgentCli = (row: Row) =>
  row.binding?.source_kind === "npm" ||
  row.binding?.mode === "SingleBinaryCli";

// Verification is independent of update availability. One row may need both.
export function matches(row: Row, event: Progress | undefined, tab: number) {
  switch (tab) {
    case 1:
      return discovered(row);
    case 2:
      return !row.binding.verified;
    case 3:
      return (
        !abnormal(row, event) &&
        !row.version_only &&
        ["Current", "Ahead"].includes(row.report.status)
      );
    case 5:
      return !!row.binding?.watch;
    case 4:
      return abnormal(row, event);
    case 6:
      return isAgentCli(row);
    case 7:
      return !isAgentCli(row) && !row.binding?.watch;
    default:
      return true;
  }
}
export function size(bytes: number) {
  if (!bytes) return "0 MB";
  if (bytes < 100000)
    return bytes < 1000 ? bytes + " B" : (bytes / 1000).toFixed(1) + " KB";
  return (bytes / 1000000).toFixed(1) + " MB";
}
export function reason(text: string) {
  if (/ChecksumMismatch/i.test(text))
    return "安装包与 SHA-256 摘要不一致，已停止安装，请手动核对发布页";
  if (text.includes("手动核对发布页") || text.includes("手动更新")) return text;
  if (/ChecksumMismatch|Checksum file|SHA-256/i.test(text))
    return "安装包校验失败，请重新下载或核对发布说明";
  if (/ProcessInUse/.test(text)) return "软件仍在运行，请关闭后重试";
  if (/os error 1223/.test(text)) return "已取消管理员授权";
  if (/Installer exited with code/.test(text))
    return text.replace("Installer exited with code", "安装程序退出，错误代码");
  if (/GitHub rate limit|GitHub 429/i.test(text))
    return "GitHub 请求次数已用完，请稍后重试或在设置中添加令牌";
  if (/error sending request|timed out|connection refused/i.test(text))
    return "网络连接失败，请检查网络与代理设置";
  if (/Expected .*found /.test(text)) return "安装后的软件版本与预期不符";
  if (/missing executable|missing installation|missing target/i.test(text))
    return "未找到原程序，请检查安装目录";
  if (/Unable to verify installed version/.test(text))
    return "安装后无法读取版本，请检查软件所在目录";
  if (/Another OneUp update is active/.test(text))
    return "其他更新任务正在进行，请稍后重试";
  if (/HTTP status|GitHub [45]\d\d/i.test(text))
    return "无法访问发布页面或下载文件，请检查网络与仓库权限";
  if (/Already current or ahead/.test(text))
    return "本机已是最新版本，请重新检查更新";
  if (/Unsupported package type/.test(text)) return "暂不支持此安装包格式";
  if (/No unique matching variant/.test(text))
    return "无法确定唯一的安装包，请检查文件名规则";
  return text.replace(/^Rolled back: /, "");
}
export function summary(events: Progress[], name?: string) {
  const errors = events.filter((e) => e.stage === "Failed");
  const restored = events.filter((e) => e.stage === "RolledBack");
  const changes = events.filter((e) => e.stage === "PlanChanged");
  const done = events.filter((e) => e.stage === "Completed");
  const parts: string[] = [];
  if (errors.length)
    parts.push(
      errors.length +
        " 项更新未完成 · " +
        reason(errors[0].reason || "请查看软件详情"),
    );
  if (restored.length)
    parts.push(
      restored.length +
        " 项已恢复原版本 · " +
        reason(restored[0].reason || "请查看软件详情"),
    );
  if (changes.length)
    parts.push(
      (changes.length > 1 ? changes.length + " 项 · " : "") + changes[0].reason,
    );
  if (done.length) {
    const version = done[0].new_version;
    parts.push(
      name && version
        ? name + " 已更新至 v" + version.replace(/^v/i, "")
        : done.length + " 项更新完成",
    );
    if (done.some((e) => e.auto_clean && !e.warning))
      parts.push(
        "已自动删除临时安装包（释放 " +
          size(done.reduce((n, e) => n + (e.cleaned_bytes || 0), 0)) +
          "）",
      );
    if (done.some((e) => e.auto_clean === false))
      parts.push("安装包已保留在下载缓存中");
    const warning = done.find((e) => e.warning)?.warning;
    if (warning) parts.push(warning);
  }
  return parts.join(" · ");
}

export function selection(rows: Row[], ids: string[], updates: Row[]) {
  const picked = rows.filter(
    (r) => !r.binding.watch && ids.includes(r.binding.id),
  );
  return {
    picked,
    targets: picked.length
      ? picked.filter(ready)
      : updates.filter((r) => !r.binding.watch),
    unverified: picked.filter((r) => !r.binding.verified),
  };
}
export const held = (r: Row) =>
  r.check_state === "Limited" || r.check_state === "Deferred";
export function totals(rows: Row[]) {
  let checked = 0,
    cached = 0,
    failed = 0,
    pending = 0,
    found = 0,
    updates = 0;
  for (const r of rows) {
    if (held(r) || r.check_state === "Unchecked") {
      pending++;
      continue;
    }
    if (discovered(r)) found++;
    if (r.report.error || r.check_state === "Failed") {
      failed++;
      continue;
    }
    if (r.check_state === "Cached") cached++;
    else checked++;
    if (ready(r)) updates++;
  }
  return { checked, cached, failed, pending, found, updates };
}
export function checkSummary(rows: Row[], paused = false, available?: number) {
  const { checked, cached, failed, pending, found } = totals(rows);
  const updates = paused
    ? 0
    : rows.filter((r) => ready(r) && r.binding?.verified).length;
  return [
    checked && "已检查 " + checked + " 款",
    cached && "沿用 " + cached + " 款的记录",
    found
      ? "发现 " +
        found +
        " 款新版，其中 " +
        (available ?? updates) +
        " 款可安装"
      : failed || pending
        ? "更新情况尚未确认"
        : "",
    failed && failed + " 款检查失败",
    pending && pending + " 款未检查",
  ]
    .filter(Boolean)
    .join("，");
}
