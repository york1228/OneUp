import { useEffect, useRef, useState, type ReactNode } from "react";
import Markdown from "react-markdown";
import gfm from "remark-gfm";
import { confirm } from "@tauri-apps/plugin-dialog";
import {
  ArrowUp,
  ExternalLink,
  FolderOpen,
  Pencil,
  RefreshCw,
  Trash2,
  X,
  File,
  History,
} from "lucide-react";
import {
  api,
  fields,
  type Binding,
  type Row,
  type Mode,
  type Detail,
  type Run,
  type Progress,
} from "./api";
import { reason, ready, held } from "./state";
import {
  isMissingChecksum,
  packageLabel,
  needsPackage,
  waitText,
} from "./checks";
import { evidence, modes, stages, statuses } from "./zh";
import { RollbackButton, RollbackDialog, isValidRollback } from "./rollback";
import {
  GitHubInstallPanel,
  pickInitialAddMode,
  type AddModalMode,
} from "./AddAppModal";
import { NpmInstallPanel } from "./NpmInstallPanel";
import { listen } from "@tauri-apps/api/event";
import type { NpmLogEvent } from "./api";

type Common = {
  onClose: () => void;
  disabled: boolean;
  run: Run;
  onSave: (binding: Binding) => void;
};
export type PresencePhase = "closed" | "entering" | "open" | "closing";

const inertCounts = new WeakMap<HTMLElement, number>();

function acquireInert(el: HTMLElement) {
  const next = (inertCounts.get(el) ?? 0) + 1;
  inertCounts.set(el, next);
  el.inert = true;
}

function releaseInert(el: HTMLElement) {
  const next = Math.max(0, (inertCounts.get(el) ?? 1) - 1);
  if (next === 0) {
    inertCounts.delete(el);
    el.inert = false;
  } else {
    inertCounts.set(el, next);
  }
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function scheduleFrame(cb: () => void): { kind: "raf" | "timeout"; id: number } {
  if (
    typeof window !== "undefined" &&
    typeof window.requestAnimationFrame === "function"
  ) {
    return { kind: "raf", id: window.requestAnimationFrame(cb) };
  }
  return { kind: "timeout", id: Number(setTimeout(cb, 16)) };
}

function cancelFrame(handle: { kind: "raf" | "timeout"; id: number } | null) {
  if (!handle) return;
  if (
    handle.kind === "raf" &&
    typeof window !== "undefined" &&
    typeof window.cancelAnimationFrame === "function"
  ) {
    window.cancelAnimationFrame(handle.id);
  } else {
    clearTimeout(handle.id);
  }
}

export function computePresencePhase(
  open: boolean,
  current: PresencePhase,
): PresencePhase {
  if (open) return current === "open" ? "open" : "entering";
  return current === "closed" ? "closed" : "closing";
}

export function useAnimatedPresence<T>(
  value: T | null | undefined,
  exitMs = 240,
) {
  const [cached, setCached] = useState<T | null>(value ?? null);
  const [phase, setPhase] = useState<PresencePhase>(
    value != null ? "open" : "closed",
  );
  const phaseRef = useRef<PresencePhase>(phase);
  phaseRef.current = phase;
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const frameRef = useRef<{ kind: "raf" | "timeout"; id: number } | null>(null);

  const clearTimers = () => {
    if (timerRef.current) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    if (frameRef.current) {
      cancelFrame(frameRef.current);
      frameRef.current = null;
    }
  };

  useEffect(() => {
    clearTimers();
    if (value != null) {
      setCached(value);
      const next = computePresencePhase(true, phaseRef.current);
      if (next === "entering" && prefersReducedMotion()) {
        phaseRef.current = "open";
        setPhase("open");
      } else {
        phaseRef.current = next;
        setPhase(next);
        if (next === "entering") {
          frameRef.current = scheduleFrame(() => {
            frameRef.current = scheduleFrame(() => {
              frameRef.current = null;
              phaseRef.current = "open";
              setPhase("open");
            });
          });
        }
      }
    } else {
      const next = computePresencePhase(false, phaseRef.current);
      if (next === "closed" || prefersReducedMotion()) {
        phaseRef.current = "closed";
        setPhase("closed");
        setCached(null);
      } else {
        phaseRef.current = "closing";
        setPhase("closing");
        timerRef.current = setTimeout(() => {
          timerRef.current = null;
          phaseRef.current = "closed";
          setPhase("closed");
          setCached(null);
        }, exitMs + 80);
      }
    }
    return clearTimers;
  }, [value, exitMs]);

  const finishExit = () => {
    if (phaseRef.current === "closing") {
      clearTimers();
      phaseRef.current = "closed";
      setPhase("closed");
      setCached(null);
    }
  };

  return {
    mounted: phase !== "closed" && cached != null,
    item: cached,
    closing: phase === "closing",
    phase,
    phaseClass:
      phase === "open"
        ? "is-open"
        : phase === "closing"
          ? "is-closing"
          : "is-entering",
    finishExit,
  };
}

export function Overlay({
  title,
  drawer = false,
  icon,
  closing = false,
  phaseClass = "is-open",
  onTransitionEnd,
  onClose,
  children,
}: {
  title: string;
  drawer?: boolean;
  icon?: ReactNode;
  closing?: boolean;
  phaseClass?: string;
  onTransitionEnd?: () => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const backdrop = useRef<HTMLDivElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (closing) return;
    const prior = document.activeElement as HTMLElement | null;
    const container = backdrop.current;
    // Never mark an ancestor of this overlay inert (prevents freezing clicks/scroll/Esc).
    const outside = Array.from(
      document.querySelectorAll<HTMLElement>("aside,main"),
    ).filter((el) => !container || !el.contains(container));
    outside.forEach(acquireInert);
    root.current?.focus({ preventScroll: true });
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented) {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current();
      }
    };
    window.addEventListener("keydown", handleKey);
    return () => {
      window.removeEventListener("keydown", handleKey);
      outside.forEach(releaseInert);
      prior?.focus?.({ preventScroll: true });
    };
  }, [closing]);

  const stateClass = drawer
    ? closing
      ? "is-closing"
      : phaseClass || "is-open"
    : "";

  return (
    <div
      ref={backdrop}
      className={
        "overlay " + (drawer ? "slide" : "modal-wrap") + (stateClass ? " " + stateClass : "")
      }
      onMouseDown={(e) => {
        if (!closing && e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={root}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={title}
        className={drawer ? "drawer" : "modal"}
        onTransitionEnd={(e) => {
          if (
            drawer &&
            closing &&
            e.target === e.currentTarget &&
            e.propertyName === "transform"
          ) {
            onTransitionEnd?.();
          }
        }}
      >
        <div className="dialoghead">
          <h2 className="flex items-center gap-3">
            {icon}
            {title}
          </h2>
          <button
            type="button"
            className="ghost icon"
            onClick={() => {
              if (!closing) onClose();
            }}
            aria-label="关闭"
          >
            <X />
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}

export function Editor({
  row,
  initial,
  initialTab,
  onInstalled,
  onOpenApp,
  onUpgradeApp,
  onClose,
  onSave,
  run,
  disabled,
}: Common & {
  row?: Row;
  initial?: Partial<Binding>;
  initialTab?: AddModalMode;
  onInstalled?: (message: string, appId?: string) => Promise<void>;
  onOpenApp?: (appId: string) => void;
  onUpgradeApp?: (appId: string) => void;
}) {
  const [tab, setTab] = useState<AddModalMode>(() =>
    row ? "manual" : (initialTab ?? pickInitialAddMode(initial)),
  );
  const [b, set] = useState<Binding>(() =>
    row
      ? fields(row)
      : {
          name: "",
          repository: "",
          path: "",
          mode: "Portable",
          asset_pattern: null,
          include_prerelease: false,
          skipped_tag: null,
          ...initial,
        },
  );
  const change = (patch: Partial<Binding>) =>
    set((old) => ({ ...old, ...patch }));
  const pick = (dir: boolean) =>
    run("读取程序", async () => {
      const path = await api.pick(dir);
      if (!path) return;
      const [exe, mode] = await api.detect(path);
      change({
        path: exe,
        mode,
        name:
          b.name ||
          exe
            .split(/[\\/]/)
            .pop()!
            .replace(/\.exe$/i, ""),
      });
    });
  return (
    <Overlay
      title={row ? "编辑软件信息" : "从 GitHub 关注或安装"}
      onClose={onClose}
    >
      {!row && (
        <div className="add-mode-tabs" role="tablist" aria-label="添加方式">
          <button
            type="button"
            role="tab"
            aria-selected={tab === "github"}
            className={"add-mode-tab" + (tab === "github" ? " active" : "")}
            onClick={() => setTab("github")}
          >
            GitHub 链接
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "npm"}
            className={"add-mode-tab" + (tab === "npm" ? " active" : "")}
            onClick={() => setTab("npm")}
          >
            npm 包
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "manual"}
            className={"add-mode-tab" + (tab === "manual" ? " active" : "")}
            onClick={() => setTab("manual")}
          >
            绑定本地程序
          </button>
        </div>
      )}
      {!row && tab === "npm" ? (
        <NpmInstallPanel
          onClose={onClose}
          onInstalled={onInstalled ?? (async () => {})}
          onOpenApp={onOpenApp ?? (() => {})}
          disabled={disabled}
        />
      ) : !row && tab === "github" ? (
        <GitHubInstallPanel
          initialRepo={initial?.repository}
          onClose={onClose}
          onInstalled={onInstalled ?? (async () => {})}
          onOpenApp={onOpenApp ?? (() => {})}
          onUpgradeApp={onUpgradeApp ?? (() => {})}
          onSwitchManual={(repo) => {
            if (repo) change({ repository: repo });
            setTab("manual");
          }}
          disabled={disabled}
        />
      ) : (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            onSave({
              ...b,
              repository: b.repository.trim(),
              asset_pattern: b.asset_pattern?.trim() || null,
              skipped_tag:
                b.repository === row?.binding.repository ? b.skipped_tag : null,
            });
          }}
        >
          <label>
            GitHub 仓库
            <input
              required
              placeholder="owner/repo 或 https://github.com/owner/repo"
              value={b.repository}
              onChange={(e) => change({ repository: e.target.value })}
            />
          </label>
          <label>
            本地程序
            <input
              required
              placeholder="选择 .exe 或安装目录"
              value={b.path}
              onChange={(e) => change({ path: e.target.value })}
            />
          </label>
          <div className="actions">
            <button
              type="button"
              disabled={disabled}
              onClick={() => pick(false)}
            >
              <File />
              选择 .exe
            </button>
            <button
              type="button"
              disabled={disabled}
              onClick={() => pick(true)}
            >
              <FolderOpen />
              选择安装目录
            </button>
          </div>
          <div className="grid grid-cols-2 gap-4">
            <label>
              软件名称
              <input
                required
                value={b.name}
                onChange={(e) => change({ name: e.target.value })}
              />
            </label>
            <label>
              安装方式
              <select
                value={b.mode}
                onChange={(e) => change({ mode: e.target.value as Mode })}
              >
                {Object.entries(modes).map(([m, label]) => (
                  <option key={m} value={m}>
                    {label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <details>
            <summary>高级选项</summary>
            <label>
              安装包文件名规则（可选）
              <input
                placeholder="例如 tool-*-windows-x64.zip"
                value={b.asset_pattern ?? ""}
                onChange={(e) => change({ asset_pattern: e.target.value })}
              />
            </label>
            <p>
              留空时自动匹配，填写后仅接受唯一匹配的安装包。请确认仓库来源和安装范围。
            </p>
          </details>
          <div className="actions justify-end mt-6">
            <button type="button" onClick={onClose}>
              取消
            </button>
            <button disabled={disabled} className="primary">
              {row ? "保存关联" : "添加软件"}
            </button>
          </div>
        </form>
      )}
    </Overlay>
  );
}

export function ReleaseBody({
  notes,
  repo,
  open,
}: {
  notes: string;
  repo: string;
  open: (href: string) => void;
}) {
  return (
    <Markdown
      remarkPlugins={[gfm]}
      skipHtml
      components={{
        a: ({ href, children }) => (
          <a
            href={href}
            onClick={(e) => {
              e.preventDefault();
              if (href) void open(new URL(href, repo + "/").href);
            }}
          >
            {children}
          </a>
        ),
        img: ({ alt }) => <span>{alt}</span>,
      }}
    >
      {notes}
    </Markdown>
  );
}
export function Details({
  icon,
  checking,
  row,
  event,
  closing = false,
  phaseClass = "is-open",
  onTransitionEnd,
  onClose,
  onCheck,
  onForce,
  checkBlocked,
  onPublic,
  onVerify,
  onIgnore,
  reviewing,
  wait,
  paused,
  onSave,
  onEdit,
  onUpdate,
  onRollback,
  onRemove,
  onSeen,
  onInstall,
  disabled,
  run,
}: Common & {
  row: Row;
  event?: Progress;
  icon: ReactNode;
  checking: boolean;
  closing?: boolean;
  phaseClass?: string;
  onTransitionEnd?: () => void;
  onCheck: () => void;
  onForce: () => void;
  checkBlocked: boolean;
  onPublic: () => void;
  onVerify: () => void;
  onIgnore: () => void;
  reviewing: boolean;
  wait: number;
  paused: boolean;
  onEdit: () => void;
  onUpdate: () => void;
  onRollback: () => Promise<void>;
  onRemove: () => void;
  onSeen: () => void;
  onInstall: () => void;
}) {
  const { binding: b, report: r, notes } = row;
  const [pattern, set] = useState(b.asset_pattern ?? "");
  const [history, logs] = useState<Detail["history"]>([]);
  const [backup, setBackup] = useState<Detail["rollback"]>(null);
  const [undo, setUndo] = useState<Detail["rollback"]>(null);
  const [failure, fail] = useState("");
  const [npmLogs, setNpmLogs] = useState<string[]>([]);
  const isNpm = b.source_kind === "npm";
  useEffect(() => {
    if (!isNpm) return;
    let unlisten: (() => void) | undefined;
    void listen<NpmLogEvent>("oneup://npm-log", ({ payload }) => {
      if (payload.id === b.id) {
        setNpmLogs((old) => [...old.slice(-120), payload.line]);
      }
    }).then((stop) => {
      unlisten = stop;
    });
    return () => {
      unlisten?.();
    };
  }, [b.id, isNpm]);
  useEffect(() => {
    if (disabled || b.watch) return;
    let canceled = false;
    api
      .detail(b.id)
      .then((d) => {
        if (!canceled) {
          logs(d.history);
          setBackup(d.rollback);
        }
      })
      .catch((e) => fail(String(e)));
    return () => {
      canceled = true;
    };
  }, [b.id, disabled]);
  const open = (href: string) => run("打开链接", () => api.external(href));
  const repo = "https://github.com/" + b.repository;
  const patch = (x: Partial<Binding>) => onSave({ ...fields(row), ...x });
  if (b.watch) {
    const w = b.watch;
    return (
      <Overlay
        drawer
        icon={icon}
        title={b.name}
        closing={closing}
        phaseClass={phaseClass}
        onTransitionEnd={onTransitionEnd}
        onClose={onClose}
      >
        <div className="drawerbody">
          <div className="flex gap-2 items-center">
            <button className="link" onClick={() => open(repo)}>
              {b.repository}
              <ExternalLink />
            </button>
            <em>仅关注</em>
          </div>
          <div className="between my-5">
            上次已读版本<code>{w.seen_version || "尚未读过"}</code>
          </div>
          <div className="between">
            最新发布版本<code>{w.latest_version || "等待首次发布"}</code>
          </div>
          <div className="actions my-5 flex-wrap">
            {w.seen_version !== w.latest_version && (
              <button className="primary" disabled={disabled} onClick={onSeen}>
                标记已读
              </button>
            )}
            <button disabled={disabled || checkBlocked} onClick={onCheck}>
              {checking ? "正在检查…" : "检查更新"}
            </button>
            <button onClick={() => open(w.release_url)}>
              查看发布页
              <ExternalLink />
            </button>
          </div>
          {r.error && <p role="alert">{r.error}</p>}
          <h3>发布说明</h3>
          <div className="markdown">
            {notes ? (
              <ReleaseBody notes={notes} repo={repo} open={open} />
            ) : (
              <p>暂无发布说明，可前往发布页查看。</p>
            )}
          </div>
          <div className="actions my-5 flex-wrap">
            <button className="tint" disabled={disabled} onClick={onInstall}>
              下载并安装到本地
            </button>
            <button disabled={disabled} onClick={onRemove}>
              取消关注
            </button>
          </div>
        </div>
      </Overlay>
    );
  }
  if (undo && !isNpm)
    return (
      <Overlay
        title={"回退 " + b.name}
        onClose={() => {
          if (!disabled) setUndo(null);
        }}
      >
        <RollbackDialog
          info={undo}
          {...{ row, run, disabled }}
          onRollback={async () => {
            setBackup(null);
            await onRollback();
          }}
          close={() => setUndo(null)}
        />
      </Overlay>
    );
  if (isNpm) {
    const pkg = b.npm_package ?? b.repository;
    const pm = b.package_manager ?? "npm";
    const npmUrl = "https://www.npmjs.com/package/" + pkg;
    const targetVer = r.latest?.replace(/^v/i, "") ?? "";
    const upgradeCmd =
      pm === "npm"
        ? `npm install -g ${pkg}@${targetVer || "latest"}`
        : `${pm} add -g ${pkg}@${targetVer || "latest"}`;
    const runNpmUpgrade = () =>
      run("升级 " + b.name, async () => {
        if (!targetVer) return;
        setNpmLogs([]);
        const res = await api.upgradeNpm(b.id, targetVer);
        setNpmLogs(res.logs);
        await onRollback();
        return `${b.name} 已升级至 v${res.to_version}`;
      });
    const runNpmRollback = () => {
      if (!backup) return;
      void run("回退 " + b.name, async () => {
        setNpmLogs([]);
        const ver = await api.rollbackNpm(b.id, backup.generation);
        setBackup(null);
        await onRollback();
        return `${b.name} 已回退到 v${ver}`;
      });
    };
    return (
      <Overlay
        drawer
        icon={icon}
        title={b.name}
        closing={closing}
        phaseClass={phaseClass}
        onTransitionEnd={onTransitionEnd}
        onClose={onClose}
      >
        <div className="drawerbody">
          <div className="flex gap-2 items-center flex-wrap">
            <button className="link" onClick={() => open(npmUrl)}>
              {pkg}
              <ExternalLink />
            </button>
            <span className="skill-source-tag">Agent CLI</span>
            <span className="skill-link-tag">免额度</span>
          </div>
          {checking && <p role="status">正在检查 {b.name}…</p>}
          <div className="actions my-5 flex-wrap">
            {!b.verified && (
              <>
                <button disabled={disabled} onClick={onVerify}>
                  确认来源
                </button>
                <button disabled={disabled} onClick={onIgnore}>
                  忽略
                </button>
              </>
            )}
            {b.verified && r.status === "UpdateAvailable" && targetVer && (
              <button
                className="primary"
                disabled={disabled}
                onClick={() => void runNpmUpgrade()}
              >
                <ArrowUp />
                立即升级至 v{targetVer}
              </button>
            )}
            <button disabled={disabled} onClick={onCheck}>
              <RefreshCw className={checking ? "animate-spin" : ""} />
              {checking ? "检查中…" : "检查更新"}
            </button>
            {isValidRollback(backup) && (
              <button disabled={disabled} onClick={runNpmRollback}>
                回退到 v{backup.from_version}
              </button>
            )}
          </div>
          {!isValidRollback(backup) && (
            <p className="rollback-empty-hint">
              版本回退：暂无可回退记录（经 OneUp 升级后自动保留 14 天）
            </p>
          )}
          {r.error && <p className="danger">{reason(r.error)}</p>}
          <dl className="panel info">
            <dt>npm 包名</dt>
            <dd>
              <code>{pkg}</code>
            </dd>
            <dt>本地版本</dt>
            <dd>
              <code>{r.local?.normalized ?? b.last_known_version ?? "未知"}</code>
            </dd>
            <dt>最新版本</dt>
            <dd>
              <code>{r.latest ?? "—"}</code> · {statuses[r.status]}
            </dd>
            <dt>升级方式</dt>
            <dd>
              <code>{upgradeCmd}</code>
            </dd>
            <dt>安装路径</dt>
            <dd>{b.install_path || "仅关注"}</dd>
            <dt>上次检查</dt>
            <dd>
              {row.checked_at
                ? new Date(row.checked_at * 1000).toLocaleString("zh-CN")
                : "暂无记录"}
              {row.check_state === "Cached" && "（缓存）"}
            </dd>
          </dl>
          {npmLogs.length > 0 && (
            <section>
              <h3>升级日志</h3>
              <div className="npm-term" role="log">
                {npmLogs.map((line, i) => (
                  <div
                    key={i}
                    className={
                      line.startsWith(">")
                        ? "cmd"
                        : line.startsWith("✓")
                          ? "ok"
                          : ""
                    }
                  >
                    {line}
                  </div>
                ))}
              </div>
            </section>
          )}
          {notes && (
            <section>
              <h3>版本信息</h3>
              <div className="panel markdown">
                <ReleaseBody notes={notes} repo={npmUrl} open={open} />
              </div>
            </section>
          )}
          <section>
            <h3>
              <History />
              最近记录
            </h3>
            {failure && <p>{failure}</p>}
            {!history.length ? (
              <p>暂无记录</p>
            ) : (
              history.map((h, i) => <HistoryEntry key={i} h={h} />)
            )}
          </section>
          <div className="between mt-7">
            <span />
            <button
              className="danger ghost"
              disabled={disabled}
              onClick={async () => {
                if (
                  await confirm(
                    "OneUp 将停止追踪「" +
                      b.name +
                      "」，不会卸载程序或删除任何本地配置。",
                    {
                      title: "从列表移除",
                      kind: "warning",
                      okLabel: "从列表移除",
                      cancelLabel: "取消",
                    },
                  )
                )
                  onRemove();
              }}
            >
              <Trash2 />
              从列表移除
            </button>
          </div>
        </div>
      </Overlay>
    );
  }
  return (
    <Overlay
      drawer
      icon={icon}
      title={b.name}
      closing={closing}
      phaseClass={phaseClass}
      onTransitionEnd={onTransitionEnd}
      onClose={onClose}
    >
      <div className="drawerbody">
        <div className="flex gap-2 items-center flex-wrap">
          <button className="link" onClick={() => open(repo)}>
            {b.repository}
            <ExternalLink />
          </button>
          <em>{modes[b.mode]}</em>
        </div>
        {checking && <p role="status">正在检查 {b.name}...</p>}
        <div className="actions my-5 flex-wrap">
          {!b.verified && (
            <>
              <button disabled={disabled} onClick={onVerify}>
                确认来源
              </button>
              <button disabled={disabled} onClick={onIgnore}>
                忽略
              </button>
            </>
          )}
          {b.verified && ready(row) && (
            <button
              className="primary"
              disabled={disabled || paused}
              onClick={onUpdate}
            >
              <ArrowUp />
              立即更新
            </button>
          )}
          <button
            disabled={disabled || checkBlocked}
            aria-busy={checking || undefined}
            onClick={onCheck}
          >
            <RefreshCw className={checking ? "animate-spin" : ""} />
            {checking ? "检查中…" : "检查更新"}
          </button>
          {needsPackage(row) && (
            <button disabled={disabled || paused} onClick={onForce}>
              {reviewing
                ? "正在核对安装包"
                : r.error
                  ? "重试核对"
                  : "核对安装包"}
            </button>
          )}
          <button className="link" onClick={() => open(repo + "/releases")}>
            查看发布页
            <ExternalLink />
          </button>
          <RollbackButton
            info={backup}
            disabled={disabled}
            onSelect={setUndo}
          />
          <button
            disabled={disabled}
            onClick={() => run("打开目录", () => api.explorer("install", b.id))}
          >
            <FolderOpen />
            打开安装目录
          </button>
        </div>
        {!isValidRollback(backup) && (
          <p className="rollback-empty-hint">
            版本回退：暂无可回退记录（经 OneUp 更新后自动保留 14 天）
          </p>
        )}
        {row.web_access && row.web_access !== "ApiOnly" && (
          <p>
            <button className="link" disabled={disabled} onClick={onPublic}>
              {row.web_access !== "Disabled"
                ? "仅使用 API 检查"
                : "恢复自动判断检查方式"}
            </button>
          </p>
        )}
        {row.version_only && (
          <p>
            已查到发布版本。
            {needsPackage(row) &&
              (paused
                ? "安装包核对暂缓，" + waitText(wait)
                : "OneUp 核对安装包后才能安装。")}
          </p>
        )}
        {event && (
          <p
            className={
              event.stage === "PlanChanged"
                ? "amber"
                : event.reason
                  ? "danger"
                  : "accent"
            }
          >
            {stages[event.stage]} {event.reason && reason(event.reason)}
          </p>
        )}
        {r.error && (
          <p className={isMissingChecksum(r.error) ? "amber" : "danger"}>
            {reason(r.error)}
          </p>
        )}
        <dl className="panel info">
          <dt>本地版本</dt>
          <dd>
            <code>{r.local?.normalized ?? b.last_known_version ?? "未知"}</code>{" "}
            {!r.local && b.last_known_version && <em>上次识别</em>}
          </dd>
          <dt>
            {held(row) || (r.error && !needsPackage(row))
              ? "上次发布版本"
              : "发布版本"}
          </dt>
          <dd>
            <code>{r.latest ?? "—"}</code> ·{" "}
            {held(row)
              ? "尚未检查"
              : row.version_only || r.status === "UpdateAvailable"
                ? packageLabel(row, paused, reviewing)
                : row.check_state === "Cached" && r.status === "Current"
                  ? "上次检查时已是最新"
                  : statuses[r.status]}
          </dd>
          <dt>上次成功检查</dt>
          <dd>
            {row.checked_at
              ? new Date(row.checked_at * 1000).toLocaleString("zh-CN")
              : "暂无记录"}
            {row.check_state === "Cached" && "（缓存）"}
          </dd>
          <dt>安装目录</dt>
          <dd>{b.install_path}</dd>
          <dt>可执行文件</dt>
          <dd>{b.executable}</dd>
          <dt>匹配来源</dt>
          <dd>
            {[...new Set(row.sources.map(evidence))].join(" · ") || "手动关联"}
          </dd>
          <dt>自带更新</dt>
          <dd>
            {r.app.updater_hints.length
              ? "发现软件自带的更新设置"
              : "未发现更新设置"}
          </dd>
          <dt>匹配安装包</dt>
          <dd>
            <code>{r.matched_asset ?? "暂无匹配"}</code>
          </dd>
          <dt>文件名</dt>
          <dd>
            {b.asset_rule && !b.asset_pattern && (
              <code>{JSON.stringify(b.asset_rule)}</code>
            )}
            <div className="flex gap-2">
              <input
                aria-label="文件名规则"
                placeholder="自动匹配"
                value={pattern}
                onChange={(e) => set(e.target.value)}
              />
              <button
                disabled={disabled || pattern === (b.asset_pattern ?? "")}
                onClick={() => patch({ asset_pattern: pattern.trim() || null })}
              >
                保存
              </button>
            </div>
          </dd>
        </dl>
        <div className="between">
          <label className="switch">
            <input
              type="checkbox"
              checked={b.include_prerelease}
              disabled={disabled}
              onChange={(e) => patch({ include_prerelease: e.target.checked })}
            />
            接收预发布版{" "}
            <span
              className="help"
              title="开启后会一并提醒 beta / rc 等测试尝鲜版，可能不如正式版稳定"
            >
              ?
            </span>
          </label>
          {(b.skipped_tag || r.status === "UpdateAvailable") && (
            <button
              className="small"
              disabled={disabled || (!r.latest && !b.skipped_tag)}
              onClick={() =>
                patch({ skipped_tag: b.skipped_tag ? null : r.latest })
              }
            >
              {b.skipped_tag ? "取消跳过 " + b.skipped_tag : "跳过此版本"}
            </button>
          )}
        </div>
        <section>
          <div className="between">
            <h3>更新说明</h3>
          </div>
          <div className="panel markdown">
            {notes ? (
              <ReleaseBody notes={notes} repo={repo} open={open} />
            ) : (
              <p>
                {r.latest ? "该版本没有发布说明" : "检查更新后可查看发布说明"}
              </p>
            )}
          </div>
        </section>
        <section>
          <h3>
            <History />
            最近记录
          </h3>
          {failure && <p>{failure}</p>}
          {!history.length ? (
            <p>暂无记录</p>
          ) : (
            history.map((h, i) => <HistoryEntry key={i} h={h} />)
          )}
        </section>
        <div className="between mt-7">
          <button disabled={disabled} onClick={onEdit}>
            <Pencil />
            编辑信息
          </button>
          <button
            className="danger ghost"
            disabled={disabled}
            onClick={async () => {
              if (
                await confirm(
                  "OneUp 将停止跟踪「" +
                    b.name +
                    "」，不会卸载软件或删除任何本地文件。",
                  {
                    title: "从列表移除",
                    kind: "warning",
                    okLabel: "从列表移除",
                    cancelLabel: "取消",
                  },
                )
              )
                onRemove();
            }}
          >
            <Trash2 />
            从列表移除
          </button>
        </div>
      </div>
    </Overlay>
  );
}

export function HistoryEntry({ h }: { h: Detail["history"][number] }) {
  const rollback = h.outcome === "ManualRollback";
  return (
    <div className="history">
      <div className="between">
        <code>
          {h.from_version ?? "未知"} → {h.to_version}
        </code>
        <em className={rollback ? "rollback-badge" : undefined}>
          {
            {
              PlanChanged: "更新目标已变化",
              Succeeded: "成功",
              Failed: "失败",
              RolledBack: "已恢复原版本",
              ManualRollback: "已回退",
            }[h.outcome]
          }
        </em>
      </div>
      <small>{new Date(h.finished_at * 1000).toLocaleString("zh-CN")}</small>
      {rollback ? (
        <code>
          {h.message} · {h.asset_name}
        </code>
      ) : (
        <>
          <code>
            {h.asset_name} ·{" "}
            {h.checksum_status === "NotStarted"
              ? "尚未下载"
              : h.checksum_status === "NotProvided"
                ? "上游未提供校验值"
                : h.checksum_status.startsWith("Verified")
                  ? "已通过校验"
                  : h.checksum_status === "Mismatch"
                    ? "校验未通过"
                    : "未完成校验"}
          </code>
          {h.outcome !== "Succeeded" && <p>{reason(h.message)}</p>}
          {h.message && h.outcome !== "PlanChanged" && (
            <details>
              <summary>技术详情</summary>
              <code>{h.message}</code>
            </details>
          )}
        </>
      )}
    </div>
  );
}
