export const highlights = [
  "点击「关注 / 安装」，粘贴 GitHub 链接就能关注新发布。即使项目没有 Windows 安装包，也可以查看发布说明、标记已读。",
  "「仅关注」列表里的项目不会参与全部更新。想在本机使用时，可从详情页直接转到安装。",
  "新装软件默认弹出向导。选择静默安装后可指定位置，无法确认支持时会停止安装。已有软件仍按原设置更新。",
  "设置里可选「默认新装目录」，便携版、命令行工具和静默新装都会建议使用对应的项目子目录。",
];
export function shouldShowOnboarding(
  onboardingSeen: boolean | null | undefined,
  seenVersion: string | null | undefined,
  apps: number,
) {
  return !onboardingSeen && !seenVersion && apps === 0;
}
export function shouldShowNotes(
  seen: string | null | undefined,
  current: string,
  apps: number,
) {
  return seen !== current && (!!seen || apps > 0);
}
