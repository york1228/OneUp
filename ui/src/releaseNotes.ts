export const highlights = [
  "命令行工具和便携软件支持一键撤销最近一次更新，只恢复程序本身，自动保留你的设置与数据。",
  "安装版软件支持重新获取旧版安装包降级重装，若安装程序不允许直接降级，会先下载并校验好旧包，再引导你先卸载后安装。",
  "回退备份会跟着你设置的下载缓存目录存放，14 天后自动清理，也能在设置页随时查看占用空间并清空。",
  "回退按钮放在右侧软件详情里，回退后仍会保留新版提示，方便你随时决定是否再次更新。",
];
export function shouldShowNotes(
  seen: string | null | undefined,
  current: string,
  apps: number,
) {
  return seen !== current && (!!seen || apps > 0);
}
