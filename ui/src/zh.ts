import type { Mode, Progress, Status } from "./api";
export const modes: Record<Mode, string> = {
  UserInstaller: "用户安装版",
  SystemInstaller: "系统安装版",
  Portable: "便携版",
  SingleBinaryCli: "命令行工具",
};
export const sections = ["我的软件", "AI Skills", "设置"];
export const filters = [
  "全部",
  "可更新",
  "待核对",
  "已最新",
  "异常",
  "仅关注",
  "Agent & CLI",
  "桌面软件",
];
export const statuses: Record<Status, string> = {
  Scanned: "待检查",
  UpdateAvailable: "可更新",
  Current: "最新版",
  Ahead: "本地较新",
  Skipped: "已跳过",
  NoRelease: "暂无发布",
  NoMatchingAsset: "未找到安装包",
  UnknownVersion: "版本未知",
  Error: "检查失败",
  NeedsConfirmation: "待核对",
};
export const stages: Record<Progress["stage"], string> = {
  PlanChanged: "请再次确认",
  Queued: "排队中",
  Downloading: "下载中",
  VerifyingChecksum: "检查安装包",
  StoppingProcess: "关闭进程",
  BackingUp: "备份中",
  Installing: "安装中",
  VerifyingInstall: "验证版本",
  CleaningUp: "清理临时文件",
  Completed: "更新完成",
  RolledBack: "已恢复原版本",
  Failed: "更新失败",
};
export function evidence(s: string) {
  if (s === "Release") return "已核对发布包";
  if (/URLInfoAbout|HelpLink|registry/i.test(s)) return "软件提供的链接";
  if (/\.exe|\.dat/i.test(s)) return "软件信息匹配";
  if (/sponsor/i.test(s)) return "赞助链接";
  if (s === "GitHub") return "GitHub 项目";
  return "软件信息";
}
