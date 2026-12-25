export const highlights = [
  "新增「从 GitHub 链接安装 / 添加」功能：支持粘贴仓库地址、Release 链接或 owner/repo，自动识别适合本机的 Windows 安装包并核对 SHA-256 校验值；打开弹窗时会轻量检测剪贴板链接并提供一键填入提示，安装完成后自动纳入追踪。",
  "支持在匿名 API 额度用完时通过公开网页安全读取发布包列表与校验摘要，也可为便携版或单文件命令行工具自选安装目录，解压过程自带路径穿越与符号链接防护；未提供校验信息的安装包会明确提示前往发布页手动下载，绝不绕过校验。",
  "左侧栏新增常驻「使用引导」入口，可随时重看三步动画引导；首次使用且列表为空时，引导与空白首页均提供「立即扫描本机」和「粘贴 GitHub 链接安装」快捷入口。",
  "优化回退备份与发现路径：设置页的回退备份卡片新增清晰说明并列出每款有备份的软件、可回退版本及占用空间，点击「前往回退 →」即可直达对应软件详情；详情抽屉在暂无备份时也会柔和提示回退记录的保存规则。",
  "回退后，软件详情的「最近记录」会立即显示「已回退」、版本变化和回退时间。",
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
