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
} from "lucide-react";
import {
  api,
  type Bootstrap,
  type CacheStatus,
  type RollbackUsage,
  type Quota,
  type Run,
  type Settings,
} from "./api";

import { size } from "./state";
import { BackupStorage, clearBackups } from "./rollback";
type Props = {
  setInstallerMode: (mode: Settings["installer_mode"]) => void;
  checkSelf: () => void;
  showNotes: () => void;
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
}: Pick<Props, "run" | "refresh" | "data" | "disabled">) {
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
  const reset = () => rate({ remaining: null, limit: null });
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
      <CacheCard {...{ run, refresh, data, disabled }} />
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
      <section id="github-token" tabIndex={-1} className="panel">
        <h3>
          <KeyRound />
          网络与 GitHub 令牌
        </h3>
        <div className="between">
          <span>GitHub 个人访问令牌（可选）</span>
          {data.token_saved && (
            <small className="saved">已安全保存于 Windows 凭据管理器</small>
          )}
        </div>
        <p className="my-3">
          公开仓库无需登录。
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
        <form
          className="actions"
          onSubmit={(e) => {
            e.preventDefault();
            void run("保存令牌", async () => {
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
              data.token_saved ? "输入新令牌以替换" : "需要更高额度时可添加令牌"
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
                return "连接成功 · 剩余请求次数 " + q.remaining + "/" + q.limit;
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
