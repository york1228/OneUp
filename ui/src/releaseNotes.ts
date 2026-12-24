export const highlights = [
  "窗口标题栏会跟着深浅色主题一起变，跟随系统时也会自动切换。",
  "点击侧栏底部的「安装方式」，就能在静默安装和弹出向导之间切换。",
];
export function shouldShowNotes(
  seen: string | null | undefined,
  current: string,
  apps: number,
) {
  return seen !== current && (!!seen || apps > 0);
}
