export const highlights = [
  "勾选几款软件就能一起更新，也可以一次确认多个新发现的软件。",
  "新发现的软件可直接在右侧确认或忽略，误点忽略还能撤销。",
  "在详情里检查更新，只会检查当前软件。",
  "列表和详情会显示软件图标，找起来更快。",
  "点击左下角的 GitHub 剩余次数，就能前往设置提高额度。",
  "点击左下角的版本号，即可检查并安装 OneUp 新版本。",
];
export function shouldShowNotes(
  seen: string | null | undefined,
  current: string,
  apps: number,
) {
  return seen !== current && (!!seen || apps > 0);
}
