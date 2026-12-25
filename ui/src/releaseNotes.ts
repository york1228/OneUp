export const highlights = [
  "「我的软件」现已支持识别并追踪本机 npm / pnpm / bun 全局安装的 Agent CLI（Claude Code、Codex CLI、Gemini CLI、OpenCode 等），直连 npm 源查更新，不消耗 GitHub API 额度。",
  "Agent CLI 支持通过原包管理器精准升级、实时查看终端日志与一键回退到上一版本，也可与桌面软件一起批量更新。",
  "新增独立「AI Skills」技能库页签：自动扫描多个工具目录、解析 SKILL.md 并合并软链接共享目录，支持 Git、清单与手动关联 GitHub 三种更新来源。",
  "更新 AI Skills 前提供三重安全保护：拦截本地修改并支持「先留备份再覆盖」或「跳过此次」、展示精简增删 Diff 预览、自动保留 14 天回退快照。",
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
