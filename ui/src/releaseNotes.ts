export const highlights = [
  "修复了作者同时附带多份平台校验文件或其他组件校验文件时，误报「SHA-256 校验信息缺失或无效」的问题；匹配到对应文件时会一并核对，未覆盖时自动沿用 GitHub 官方摘要，摘要不一致仍会停止安装。",
  "修复了匿名 API 额度用完时，检查 OneUp 自身更新提示「GitHub 已暂停检查」的问题；现在会自动通过公开网页与官方校验信息完成检查。",
  "区分了「缺少校验信息」与真正的校验异常：作者未提供校验信息时改为柔和的「需手动更新」提示，不再在主列表显示刺眼红字；新发现且尚未确认来源的软件也不再在主列表弹出红色校验提示。",
  "优化了版本状态展示，将「版本相同」改为更直观的「最新版」并换用清新的翠绿配色；扫描本机与检查更新时，顶部按钮保持高亮并显示旋转图标与进度文字。",
  "移除了顶部独立的「强制刷新」按钮，保留五分钟缓存；修改令牌、代理或检查方式，或上次检查存在失败、暂缓、异常项时，点击「检查更新」会自动跳过缓存重新核对。",
  "新增三档 GitHub 额度与首次安装动画引导：默认免登录即享 60 次/小时与网页兜底，也可在设置或引导中一键授权登录（Device Flow，零敏感权限）或通过预填链接 30 秒创建令牌，立即提升至 5,000 次/小时。",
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
