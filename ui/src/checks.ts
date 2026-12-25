import type { Row, Quota } from "./api";

export const canCheck = (r: Row, q: Quota, now: number) =>
  r.binding?.source_kind === "npm" ||
  (q.retry_at ?? 0) <= now ||
  ((q.web_retry_at ?? (q.secondary ? q.retry_at : 0) ?? 0) <= now &&
    r.web_access === "Public");
export const needsPackage = (r: Row) =>
  r.binding?.source_kind !== "npm" &&
  r.version_only &&
  r.report.status === "UpdateAvailable" &&
  !!r.report.latest &&
  ["Checked", "Cached"].includes(r.check_state);
export const canUseFiles = (r: Row, q: Quota, now: number) =>
  r.binding?.source_kind === "npm" ||
  (q.retry_at ?? 0) <= now ||
  (q.remaining === 0 &&
    canCheck(r, q, now) &&
    !r.binding.include_prerelease &&
    (needsPackage(r) ||
      /^sha256:[0-9a-f]{64}$/i.test(r.reviewed_digest ?? "")));
export const isMissingChecksum = (error?: string | null) =>
  !!error && /未提供 SHA-256|缺少 SHA-256/.test(error);
export function packageLabel(r: Row, paused: boolean, checking: boolean) {
  if (r.report.status === "UpdateAvailable") {
    if (needsPackage(r)) {
      if (checking) return "正在核对安装包";
      if (paused) return "安装包核对暂缓";
      return r.report.error ? "核对失败，可重试" : "待核对安装包";
    }
    if (r.report.error) {
      if (!r.report.matched_asset) return "无合适安装包";
      return isMissingChecksum(r.report.error) ? "需手动更新" : "校验信息异常";
    }
    return r.binding.verified ? (paused ? "安装暂缓" : "可安装") : "待确认来源";
  }
  if (r.report.status === "Current") return "最新版";
  if (r.report.status === "Ahead") return "本地版本较高";
  if (r.report.status === "Skipped") return "已跳过";
  return "版本待核对";
}
export function waitText(seconds: number) {
  const left = Math.max(0, Math.ceil(seconds));
  if (!left) return "现在可以重试";
  const mins = Math.floor(left / 60);
  return (mins ? mins + " 分 " : "") + (left % 60) + " 秒后可重试";
}
