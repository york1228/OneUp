export const highlights = [
  "软件图标优先选用高清版本，在高分屏上看得更清楚。",
  "已是最新的软件只显示一次版本号，有更新时才显示箭头。",
  "下载时能看到每款软件的实时速度。",
  "安装方式改为左右点选，侧栏也能随时看到当前偏好。",
];
export function shouldShowNotes(
  seen: string | null | undefined,
  current: string,
  apps: number,
) {
  return seen !== current && (!!seen || apps > 0);
}
