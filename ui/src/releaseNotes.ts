export const highlights = [
  "无需登录就能检查公开仓库的正式版。OneUp 会自动判断检查方式，无需勾选仓库。五分钟内重复检查会沿用刚才的结果。",
  "GitHub 的常规检查额度用完后，OneUp 仍可从已知公开仓库的正式发布页核对安装包。能安全更新的软件会继续显示「更新」。",
  "新匹配的软件需要你确认来源。遇到暂时无法核对的安装包，可以重试或查看发布页。核对不会自动安装。",
  "即使作者没有单独提供校验文件，OneUp 也能用 GitHub 提供的 SHA-256 验证下载文件。若作者另附校验文件，也会一并核对。缺少可靠的校验信息或结果不一致时会停止安装。",
];
export function shouldShowNotes(
  seen: string | null | undefined,
  current: string,
  apps: number,
) {
  return seen !== current && (!!seen || apps > 0);
}
