import { useEffect, useState } from "react";
import { license, repository, version } from "../package.json";
import {
  Info,
  ExternalLink,
  FolderPlus,
  FolderOpen,
  X,
  KeyRound,
  FolderSearch,
  Database,
  HardDrive,
  Download,
  Upload,
  RotateCcw,
  Trash2,
  Sparkles,
  Terminal,
} from "lucide-react";
import {
  api,
  type Bootstrap,
  type CacheStatus,
  type CliEnvItem,
  type RollbackUsage,
  type Quota,
  type Run,
  type Settings,
  type SkillPresetDir,
} from "./api";

import { formatLocalPath, size } from "./state";
import { BackupStorage, clearBackups } from "./rollback";
import {
  DeviceFlowStatus,
  PREFILLED_TOKEN_URL,
  useDeviceFlow,
} from "./onboarding";
type Props = {
  setInstallerMode: (mode: Settings["installer_mode"]) => void;
  checkSelf: () => void;
  showNotes: () => void;
  showOnboarding: () => void;
  onOpenApp?: (appId: string, kind?: string) => void;
  data: Bootstrap;
  disabled: boolean;
  rate: (q: Quota) => void;
  quota: Quota;
  run: Run;
  refresh: () => Promise<void>;
  onImport: () => void;
};
function CacheCard({
  run,
  refresh,
  data,
  disabled,
  onOpenApp,
}: Pick<Props, "run" | "refresh" | "data" | "disabled" | "onOpenApp">) {
  const [status, show] = useState<CacheStatus>();
  const [backups, showBackups] = useState<RollbackUsage>();
  const [backupIssue, setBackupIssue] = useState(false);
  const [issue, fail] = useState("");
  const { download_cache_dir: dir, auto_clean_downloads: auto } = data.settings;
  useEffect(() => {
    if (disabled) return;
    let stale = false;
    api
      .rollbackUsage()
      .then((usage) => {
        if (!stale) {
          showBackups(usage);
          setBackupIssue(false);
        }
      })
      .catch(() => {
        if (!stale) setBackupIssue(true);
      });
    return () => {
      stale = true;
    };
  }, [dir, disabled]);
  useEffect(() => {
    let done = false;
    let timer: number;
    async function read() {
      try {
        const latest = await api.cache();
        if (!done) {
          show(latest);
          fail("");
        }
      } catch (e) {
        if (!done) fail(String(e));
      } finally {
        if (!done) timer = window.setTimeout(read, 2500);
      }
    }
    if (!disabled) void read();
    return () => {
      done = true;
      clearTimeout(timer);
    };
  }, [dir, auto, disabled]);
  async function save(path: string | null, clean: boolean) {
    const result = await api.saveCache(path, clean);
    show(result);
    fail("");
    await refresh();
    return "下载设置已保存";
  }
  return (
    <section className="panel cache">
      <div className="between">
        <h3>
          <HardDrive />
          下载缓存与空间清理
        </h3>
        <span className="usage">
          {issue
            ? "无法读取当前占用"
            : status
              ? "当前占用：" +
                size(status.size_bytes) +
                (status.file_count
                  ? "（" + status.file_count + " 个文件）"
                  : "（已清空）")
              : "正在计算占用…"}
        </span>
      </div>
      <div className="cache-path">
        <div>
          <small>{dir ? "自定义目录" : "默认目录"}</small>
          <code>{dir ?? status?.path ?? "正在读取目录…"}</code>
        </div>
        <div className="actions">
          <button
            onClick={() =>
              run("选择目录", async () => {
                const path = await api.pick(true);
                if (path) return save(path, auto);
              })
            }
          >
            <FolderPlus />
            更改目录
          </button>
          <button
            disabled={!dir}
            onClick={() => run("恢复默认目录", () => save(null, auto))}
          >
            恢复默认
          </button>
        </div>
      </div>
      {issue && <p className="danger">{issue}</p>}
      <div className="between">
        <label className="switch">
          <input
            type="checkbox"
            role="switch"
            checked={auto}
            onChange={(e) => {
              const checked = e.target.checked;
              void run("保存设置", () => save(dir, checked));
            }}
          />
          更新完成后自动删除安装包
        </label>
        <div className="actions">
          <button onClick={() => run("打开目录", api.openCache)}>
            <FolderOpen />
            打开目录
          </button>
          <button
            disabled={!status?.file_count || !!issue}
            onClick={() =>
              run("清理缓存", async () => {
                const result = await api.cleanCache();
                show(result.status);
                return "已释放 " + size(result.cleaned_bytes);
              })
            }
          >
            <Trash2 />
            立即清空
          </button>
        </div>
      </div>
      <small>
        只清理当前目录内 .oneup-cache 中的 OneUp
        下载文件。更改目录不会移动原有文件。
      </small>
      {backupIssue ? (
        <p className="danger">无法读取回退备份，请检查原缓存目录是否可用。</p>
      ) : (
        backups && (
          <BackupStorage
            usage={backups}
            onOpenApp={onOpenApp}
            clear={() => run("清空回退备份", () => clearBackups(showBackups))}
          />
        )
      )}
    </section>
  );
}
export function SettingsPage({
  setInstallerMode,
  checkSelf,
  showNotes,
  showOnboarding,
  onOpenApp,
  data,
  disabled,
  rate,
  quota,
  run,
  refresh,
  onImport,
}: Props) {
  const [token, secret] = useState("");
  const s = data.settings;
  const [proxy, change] = useState(s.proxy);
  useEffect(() => change(s.proxy), [s.proxy]);
  const save = (patch: Partial<Settings>) =>
    run("保存设置", async () => {
      await api.settings({ ...s, ...patch });
      await refresh();
      return "设置已保存";
    });
  const roots = s.scan_roots;
  const customSkillDirs = s.skill_custom_dirs ?? [];
  const disabledPresets = s.skill_presets_disabled ?? [];
  const [skillPresets, setSkillPresets] = useState<SkillPresetDir[]>([]);
  const [cliEnv, setCliEnv] = useState<CliEnvItem[]>([]);
  useEffect(() => {
    let stale = false;
    api
      .skillPresets()
      .then((list) => {
        if (!stale) setSkillPresets(list);
      })
      .catch(() => undefined);
    api
      .cliEnvStatus()
      .then((list) => {
        if (!stale) setCliEnv(list);
      })
      .catch(() => undefined);
    return () => {
      stale = true;
    };
  }, [disabledPresets.join(",")]);
  const togglePreset = (id: string, enabled: boolean) => {
    const next = enabled
      ? disabledPresets.filter((x) => x !== id)
      : [...new Set([...disabledPresets, id])];
    void save({ skill_presets_disabled: next });
  };
  const reset = () => rate({ remaining: null, limit: null });
  const flow = useDeviceFlow(async (_login, q) => {
    rate(q);
    await refresh();
  });
  const isOAuth = data.token_saved && data.auth_kind === "OAuth";
  const isPat = data.token_saved && !isOAuth;
  const statusLabel = isOAuth
    ? "已绑定 GitHub" +
      (data.github_login ? " (@" + data.github_login + ")" : "") +
      " · 5,000次/小时"
    : isPat
      ? "已配置个人令牌 · 5,000次/小时"
      : "当前：免登录 · 60次/小时";
  return (
    <fieldset className="settings" disabled={disabled}>
      <section className="panel">
        <h3>安装程序更新方式</h3>
        <div
          className="install-options"
          role="radiogroup"
          aria-label="安装程序更新方式"
        >
          {(["Silent", "Interactive"] as const).map((mode) => (
            <label key={mode} className="install-option">
              <input
                type="radio"
                name="installer_mode"
                value={mode}
                checked={s.installer_mode === mode}
                onChange={() => setInstallerMode(mode)}
              />
              <span>
                <strong>
                  {mode === "Silent" ? "静默安装（推荐）" : "弹出向导"}
                </strong>
                <small>
                  {mode === "Silent"
                    ? "自动安装，不支持时会打开向导。"
                    : "逐步确认安装选项，请保留原安装目录。"}
                </small>
              </span>
            </label>
          ))}
        </div>
      </section>
      <section className="panel">
        <h3>默认新装目录</h3>
        <p>
          新装便携版和命令行工具时，会在此目录下按仓库名创建子目录。静默新装也会建议使用该位置。已有软件的更新不受影响。
        </p>
        <div className="between path">
          <code>{s.default_install_dir || "未设置"}</code>
          <div className="actions">
            <button
              onClick={() =>
                run("选择文件夹", async () => {
                  const path = await api.pick(true);
                  if (path) {
                    await api.settings({ ...s, default_install_dir: path });
                    await refresh();
                  }
                })
              }
            >
              <FolderPlus />
              选择文件夹
            </button>
            <button
              disabled={!s.default_install_dir}
              onClick={() => save({ default_install_dir: null })}
            >
              清空
            </button>
          </div>
        </div>
      </section>
      <CacheCard {...{ run, refresh, data, disabled, onOpenApp }} />
      <section className="panel">
        <div className="between">
          <h3>
            <FolderSearch />
            扫描目录与忽略名单
          </h3>
          <button
            onClick={() =>
              run("选择目录", async () => {
                const path = await api.pick(true);
                if (!path) return;
                if (roots.some((x) => x.toLowerCase() === path.toLowerCase()))
                  return "目录已存在";
                await api.settings({ ...s, scan_roots: [...roots, path] });
                await refresh();
              })
            }
          >
            <FolderPlus />
            添加目录
          </button>
        </div>
        <p>除已安装的软件和常用目录外，还会扫描以下位置。</p>
        {roots.map((p) => (
          <div className="between path" key={p}>
            <code>{p}</code>
            <button
              aria-label={"移除 " + p}
              className="ghost icon"
              onClick={() => save({ scan_roots: roots.filter((x) => x !== p) })}
            >
              <X />
            </button>
          </div>
        ))}
        <details>
          <summary>已忽略的软件 ({data.ignored.length})</summary>
          {!data.ignored.length ? (
            <p>没有已忽略的软件</p>
          ) : (
            data.ignored.map((path) => (
              <div className="between path" key={path}>
                <code>{path}</code>
                <button
                  className="small"
                  onClick={() =>
                    run("恢复", async () => {
                      await api.ignore(path, true);
                      await refresh();
                      return "已取消忽略";
                    })
                  }
                >
                  <RotateCcw />
                  恢复
                </button>
              </div>
            ))
          )}
        </details>
      </section>
      <section className="panel">
        <div className="between">
          <h3>
            <Sparkles />
            AI Skills 扫描目录
          </h3>
          <button
            onClick={() =>
              run("选择目录", async () => {
                const path = await api.pick(true);
                if (!path) return;
                if (
                  customSkillDirs.some(
                    (x) => x.toLowerCase() === path.toLowerCase(),
                  )
                )
                  return "目录已存在";
                await api.settings({
                  ...s,
                  skill_custom_dirs: [...customSkillDirs, path],
                });
                await refresh();
                return "已添加自定义技能目录";
              })
            }
          >
            <FolderPlus />
            添加目录
          </button>
        </div>
        <p>选择要扫描的 AI Skills 预设目录，或添加自定义目录。</p>
        <div className="skill-preset-list">
          {skillPresets.map((p) => (
            <label key={p.id} className="between path skill-preset-row">
              <span className="flex items-center gap-2 min-w-0">
                <input
                  type="checkbox"
                  checked={p.enabled}
                  onChange={(e) => togglePreset(p.id, e.target.checked)}
                />
                <strong>{p.label}</strong>
                <code className="truncate">{formatLocalPath(p.path)}</code>
              </span>
              <span className={"status " + (p.exists ? "g2" : "")}>
                <i />
                {p.exists ? "已发现" : "不存在"}
              </span>
            </label>
          ))}
        </div>
        {customSkillDirs.map((p) => (
          <div className="between path" key={p}>
            <code>{formatLocalPath(p)}</code>
            <button
              aria-label={"移除 " + p}
              className="ghost icon"
              onClick={() =>
                save({
                  skill_custom_dirs: customSkillDirs.filter((x) => x !== p),
                })
              }
            >
              <X />
            </button>
          </div>
        ))}
      </section>
      <section className="panel">
        <h3>
          <Terminal />
          命令行环境检测
        </h3>
        <p>只读检测本机常用的包管理器与 Git 版本，用于 Agent CLI 与 AI Skills 更新。</p>
        <div className="cli-env-grid">
          {(cliEnv.length
            ? cliEnv
            : (["npm", "pnpm", "bun", "git"] as const).map((name) => ({
                name,
                available: false,
                version: null,
                path: null,
              }))
          ).map((item) => (
            <div key={item.name} className="cli-env-item">
              <div className="between">
                <strong>{item.name}</strong>
                <span className={"status " + (item.available ? "g2" : "")}>
                  <i />
                  {item.available ? "可用" : "未检测到"}
                </span>
              </div>
              <small>
                <code>{item.version ?? "—"}</code>
              </small>
            </div>
          ))}
        </div>
      </section>
      <section id="github-token" tabIndex={-1} className="panel">
        <div className="between">
          <h3>
            <KeyRound />
            网络与 GitHub 令牌
          </h3>
          <span className={"status " + (data.token_saved ? "g2" : "")}>
            <i />
            {statusLabel}
          </span>
        </div>
        <p className="my-3">
          公开仓库免登录即可通过公开网页兜底检查。
          {quota.remaining == null
            ? "检查时会自动记录可用额度。"
            : "最近一次 API 请求后剩余 " +
              quota.remaining +
              (quota.limit ? " / " + quota.limit : "") +
              " 次。"}
          {quota.retry_at &&
            quota.retry_at > Date.now() / 1000 &&
            " 可重试时间 " +
              new Date(quota.retry_at * 1000).toLocaleString("zh-CN")}
        </p>
        <div className="tier-grid">
          <div className="tier-card">
            <div className="between">
              <strong>方式一：一键登录 GitHub（推荐 · 15 秒）</strong>
              {isOAuth && (
                <button
                  type="button"
                  className="small"
                  onClick={() =>
                    run("退出登录", async () => {
                      flow.cancel();
                      await api.clear();
                      secret("");
                      reset();
                      await refresh();
                      return "已退出 GitHub 绑定";
                    })
                  }
                >
                  退出登录
                </button>
              )}
            </div>
            <small>
              零敏感权限，仅提升公开仓库读取额度至 5,000 次/小时，安全保存于
              Windows 凭据管理器。
            </small>
            {!isOAuth && (
              <div className="actions mt-3">
                <button
                  type="button"
                  className="primary small"
                  disabled={
                    flow.state.kind === "starting" ||
                    flow.state.kind === "polling"
                  }
                  onClick={() => void flow.start()}
                >
                  {flow.state.kind === "starting"
                    ? "正在请求授权码…"
                    : "一键登录 GitHub"}
                </button>
              </div>
            )}
            <div className="mt-3">
              <DeviceFlowStatus flow={flow} compact />
            </div>
            <details
              className="oauth-guide"
              open={data.oauth_available === false}
            >
              <summary>想用自己的 OAuth App？查看创建步骤</summary>
              <p>
                普通用户不需要自己创建，直接点「一键登录 GitHub」或下方「去创建
                GitHub Token」即可。以下仅给自编译源码或想使用独立 OAuth App
                的用户参考。
              </p>
              <ol>
                <li>
                  打开{" "}
                  <button
                    type="button"
                    className="link"
                    onClick={() =>
                      run("打开 GitHub", () =>
                        api.external(
                          "https://github.com/settings/applications/new",
                        ),
                      )
                    }
                  >
                    github.com/settings/applications/new
                  </button>
                  （或右上角头像 → Settings → 左侧最底部 Developer settings →
                  OAuth Apps → New OAuth App）。
                </li>
                <li>
                  照抄填写：Application name 填 <code>OneUp</code>，Homepage URL
                  填 <code>https://github.com/york1228/OneUp</code>，Application
                  description 填 <code>Windows GitHub 软件一键更新工具</code>
                  （选填），Authorization callback URL 填{" "}
                  <code>http://localhost</code>
                  （必填占位项，桌面端设备登录实际用不到）。
                </li>
                <li>
                  <strong>务必勾选 Enable Device Flow</strong>；
                  <strong>不需要</strong>点击生成 Client
                  Secret（桌面端设备登录只用公开的 Client ID）。
                </li>
                <li>
                  拿到以 <code>Ov23li...</code> 开头的 Client ID
                  后，启动或编译时设置环境变量{" "}
                  <code>ONEUP_GITHUB_CLIENT_ID</code>，或直接填入源码{" "}
                  <code>crates/oneup-core/src/oauth.rs</code> 的{" "}
                  <code>GITHUB_OAUTH_CLIENT_ID</code> 常量。
                </li>
              </ol>
            </details>
          </div>
          <div className="tier-card">
            <div className="between">
              <strong>方式二：手动创建个人令牌（30 秒）</strong>
              <button
                type="button"
                className="small tint"
                onClick={() =>
                  run("打开 GitHub", () => api.external(PREFILLED_TOKEN_URL))
                }
              >
                去创建 GitHub Token
                <ExternalLink size={12} />
              </button>
            </div>
            <small>
              1. 打开预填页 → 2. 拉到底点 Generate token → 3.
              复制粘回下方保存（零敏感权限）。
            </small>
            <form
              className="actions mt-3"
              onSubmit={(e) => {
                e.preventDefault();
                void run("保存令牌", async () => {
                  flow.cancel();
                  await api.token(token);
                  secret("");
                  reset();
                  await refresh();
                  return "令牌已安全保存";
                });
              }}
            >
              <input
                type="password"
                autoComplete="new-password"
                aria-label="GitHub 令牌"
                placeholder={
                  data.token_saved
                    ? "输入新令牌以替换"
                    : "粘贴生成的 ghp_ / github_pat_ 令牌"
                }
                value={token}
                onChange={(e) => secret(e.target.value)}
              />
              <button disabled={!token.trim()} className="tint">
                保存
              </button>
              <button
                type="button"
                onClick={() =>
                  run("连接 GitHub", async () => {
                    const q = await api.test();
                    rate(q);
                    return (
                      "连接成功 · 剩余请求次数 " + q.remaining + "/" + q.limit
                    );
                  })
                }
              >
                测试连接
              </button>
              <button
                type="button"
                disabled={!data.token_saved}
                onClick={() =>
                  run("清除令牌", async () => {
                    flow.cancel();
                    await api.clear();
                    secret("");
                    reset();
                    await refresh();
                    return "已清除令牌";
                  })
                }
              >
                清除令牌
              </button>
            </form>
          </div>
        </div>
        <div className="actions mt-5">
          <label htmlFor="proxy" className="shrink-0 mr-2">
            网络代理
          </label>
          <select
            id="proxy"
            value={typeof proxy === "string" ? proxy : "Custom"}
            onChange={(e) =>
              change(
                e.target.value === "Custom"
                  ? { Custom: "" }
                  : e.target.value === "Direct"
                    ? "Direct"
                    : "System",
              )
            }
          >
            <option value="System">跟随系统代理</option>
            <option value="Direct">直连</option>
            <option value="Custom">自定义代理 URL</option>
          </select>
          {typeof proxy === "object" && (
            <input
              type="url"
              value={proxy.Custom}
              placeholder="http://127.0.0.1:7890"
              onChange={(e) => change({ Custom: e.target.value })}
            />
          )}
          <button
            disabled={JSON.stringify(proxy) === JSON.stringify(s.proxy)}
            onClick={() => save({ proxy })}
          >
            保存代理
          </button>
        </div>
        {typeof proxy === "object" && (
          <small>仅支持 HTTP(S) 主机与端口，请勿填写用户名、密码或路径。</small>
        )}
      </section>
      <section className="panel">
        <h3>
          <Database />
          数据管理与日志
        </h3>
        <p>
          配置包含软件路径、关联仓库、安装包选择和偏好设置，不含令牌与更新历史。
        </p>
        <div className="actions flex-wrap mt-4">
          <button
            onClick={() =>
              run("导出", async () => {
                if (await api.export()) return "已导出配置";
              })
            }
          >
            <Upload />
            导出配置 (JSON)
          </button>
          <button
            onClick={() =>
              run("导入", async () => {
                if (await api.import()) {
                  await refresh();
                  onImport();
                  return "已合并配置";
                }
              })
            }
          >
            <Download />
            导入配置 (JSON)
          </button>
          <button onClick={() => run("打开目录", () => api.explorer("data"))}>
            <FolderOpen />
            数据目录
          </button>
          <button onClick={() => run("打开目录", () => api.explorer("logs"))}>
            <FolderOpen />
            日志目录
          </button>
        </div>
      </section>
      <section className="panel">
        <h3>
          <Info />
          关于 OneUp
        </h3>
        <div className="actions">
          <button onClick={checkSelf}>检查 OneUp 更新</button>
          <button className="link" onClick={showNotes}>
            查看本版更新说明
          </button>
          <button className="link" onClick={showOnboarding}>
            重新查看新手引导
          </button>
        </div>
        <div className="between">
          <span>
            OneUp v{version} · {license}
          </span>
          <button
            className="link"
            onClick={() => run("打开 GitHub", () => api.external(repository))}
          >
            {repository}
            <ExternalLink />
          </button>
        </div>
      </section>
    </fieldset>
  );
}
