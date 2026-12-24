import {
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { version } from "../package.json";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "@tauri-apps/api/core";
import {
  ArrowRight,
  ArrowUp,
  Check,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CloudDownload,
  LoaderCircle,
  Monitor,
  Moon,
  Plus,
  RefreshCw,
  ScanLine,
  Search,
  Settings2,
  Sun,
  X,
  GitBranch,
} from "lucide-react";
import {
  active,
  api,
  type Binding,
  type Bootstrap,
  type Candidate,
  type Progress,
  type Row,
  type Quota,
  type Run,
} from "./api";
import { modes, sections, filters, stages, statuses } from "./zh";
import {
  selection,
  ready,
  matches,
  failed,
  lastEvent,
  summary,
  reason,
} from "./state";
import { ReleaseBody, Details, Editor, Overlay } from "./overlays";
import { SettingsPage } from "./settings";
import { InstallModePicker } from "./InstallModePicker";
import { WelcomeArt } from "./welcome";
import { highlights, shouldShowNotes } from "./releaseNotes";
import type { SelfUpdate } from "./api";
import { enqueue, countdown, type Toast } from "./toast";
import { DownloadRates } from "./speed";

const empty: Bootstrap = {
  apps: [],
  ignored: [],
  settings: {
    installer_mode: "Silent",
    scan_roots: [],
    exclude_patterns: [],
    proxy: "System",
    download_cache_dir: null,
    auto_clean_downloads: true,
  },
  token_saved: false,
};
const icons = [CloudDownload, Settings2];
const themes = ["system", "light", "dark"] as const;
function ToastItem({
  item,
  dismiss,
  restore,
  disabled,
}: {
  item: Toast;
  dismiss: () => void;
  restore: (path: string) => void;
  disabled: boolean;
}) {
  const timer = useRef<ReturnType<typeof countdown>>(null);
  const remove = useEffectEvent(dismiss);
  const [leaving, leave] = useState(false);
  useEffect(() => {
    const clock = countdown(item.warning, () => leave(true));
    timer.current = clock;
    return clock.pause;
  }, [item]);
  useEffect(() => {
    if (!leaving) return;
    const id = setTimeout(() => remove(), 160);
    return () => clearTimeout(id);
  }, [leaving]);
  return (
    <div
      role="status"
      className={
        "notice" +
        (item.warning ? " problem" : "") +
        (leaving ? " leaving" : "")
      }
      onMouseEnter={() => timer.current?.pause()}
      onMouseLeave={() => timer.current?.resume()}
    >
      {item.warning ? <CircleAlert /> : <CircleCheck />}
      <span>{item.text}</span>
      {item.undoPath && (
        <button
          className="link"
          disabled={disabled}
          onClick={() => restore(item.undoPath!)}
        >
          撤销
        </button>
      )}
      <button aria-label="关闭提示" onClick={dismiss}>
        <X />
      </button>
    </div>
  );
}
function Status({
  row,
  event,
  speed,
}: {
  row: Row;
  event?: Progress;
  speed?: string;
}) {
  const state = row.report.status;
  const color = failed(event)
    ? "danger"
    : event?.stage === "PlanChanged"
      ? "amber"
      : event?.stage === "Completed"
        ? "saved"
        : "";
  if (!event)
    return (
      <span
        className={
          "status " +
          (ready(row)
            ? "g1"
            : matches(row, event, 3)
              ? "g2"
              : matches(row, event, 4)
                ? "g3"
                : "")
        }
      >
        <i />
        {statuses[state]}
      </span>
    );
  const pct =
    event.stage === "Downloading" && event.total_bytes
      ? Math.round(((event.downloaded_bytes ?? 0) * 100) / event.total_bytes)
      : null;
  return (
    <div className={"stage " + color}>
      <span className="tabular-nums">
        {event.stage === "Installing" && row.binding.mode.endsWith("Installer")
          ? "正在运行安装程序…"
          : stages[event.stage]}
        {pct != null && " · " + pct + "%"}
        {event.stage === "Downloading" && (
          <span className="speed">{speed ?? "—"}</span>
        )}
      </span>
      {active(event) && (
        <div
          role="progressbar"
          aria-label={stages[event.stage]}
          aria-valuenow={pct ?? undefined}
          className="mt-1 h-1.5 rounded-full overflow-hidden bg-slate-200/80 dark:bg-slate-700/70"
        >
          <div
            className={
              "h-full rounded-full bg-gradient-to-r from-blue-500 to-indigo-500 transition-all duration-300" +
              (pct == null ? " shimmer" : "")
            }
            style={pct == null ? undefined : { width: pct + "%" }}
          />
        </div>
      )}
    </div>
  );
}
function Tile({ name, src }: { name: string; src?: string | null }) {
  if (src) return <img className="tile" src={src} alt="" />;
  return (
    <span className={"tile color" + (name.charCodeAt(0) % 5)}>
      {name.slice(0, 1).toUpperCase()}
    </span>
  );
}
type Edit = { id?: string; initial?: Partial<Binding> };
export function App() {
  const [data, set] = useState(empty),
    [page, go] = useState(0),
    [query, search] = useState(""),
    [tab, filter] = useState(0);
  const [quota, rate] = useState<Quota>({ remaining: null, limit: null });
  const [busy, mark] = useState(""),
    [error, warn] = useState(false),
    [toasts, setToasts] = useState<Toast[]>([]);
  const serial = useRef(0);
  const [selected, choose] = useState<string[]>([]);
  const [notes, showNotes] = useState(false);
  const [upgrade, offer] = useState<SelfUpdate>();
  const [images, storeImages] = useState<Record<string, string | null>>({});
  const imageKey = (b: Row["binding"]) =>
    JSON.stringify([b.id, b.repository, b.executable]);
  const fetched = useRef(new Set<string>());
  useEffect(() => {
    const queue = data.apps
      .map((a) => a.binding)
      .filter((b) => !fetched.current.has(imageKey(b)));
    let stopped = false;
    async function worker() {
      while (!stopped && queue.length) {
        const b = queue.shift()!;
        const key = imageKey(b);
        fetched.current.add(key);
        const src = await api.icon(b.id).catch(() => null);
        if (src) storeImages((old) => ({ ...old, [key]: src }));
      }
    }
    for (let i = 0; i < 4; i++) void worker();
    return () => {
      stopped = true;
    };
  }, [data.apps]);
  const say = (
    text: string,
    warning = false,
    undoPath?: string,
    count?: number,
  ) => {
    const item = { id: serial.current++, text, warning, undoPath, count };
    setToasts((old) => enqueue(old, [item]));
  };
  const [loaded, load] = useState(false),
    [time, checked] = useState(""),
    [pending, confirmRows] = useState<Row[]>([]),
    [unmatchedQuery, searchUnmatched] = useState("");
  const [mode, theme] = useState<(typeof themes)[number]>(() => {
    const saved = localStorage.getItem("theme");
    return saved === "dark" || saved === "light" ? saved : "system";
  });
  const [candidates, inbox] = useState<Candidate[]>([]),
    [events, progress] = useState<Record<string, Progress>>({});
  const [meter] = useState(() => new DownloadRates());
  const [rates, setRates] = useState<Record<string, string>>({});
  const downloading = Object.values(events).some(
    (p) => p.stage === "Downloading",
  );
  useEffect(() => {
    if (!downloading) {
      setRates({});
      return;
    }
    const timer = setInterval(
      () => setRates(meter.sample(performance.now())),
      500,
    );
    return () => clearInterval(timer);
  }, [downloading, meter]);
  const [drawer, select] = useState(""),
    [edit, modal] = useState<Edit>();
  const lock = useRef(false);
  const run: Run = async (label, fn) => {
    if (lock.current) return;
    lock.current = true;
    mark(label);

    try {
      const msg = await fn();
      if (msg) {
        warn(false);
        say(msg);
      }
    } catch (e) {
      warn(true);
      say(String(e), true);
    } finally {
      lock.current = false;
      mark("");
    }
  };
  async function refresh() {
    set(await api.boot());
    load(true);
  }
  useEffect(() => {
    if (!isTauri()) {
      load(true);
      return;
    }
    void run("加载", async () => {
      const boot = await api.boot();
      const seen = boot.settings.last_seen_app_version;
      if (shouldShowNotes(seen, version, boot.apps.length)) showNotes(true);
      else if (!seen) {
        boot.settings.last_seen_app_version = version;
        await api.settings(boot.settings);
      }
      set(boot);
      load(true);
    });
    const closing = listen("oneup://busy", () => {
      warn(false);
      say("正在更新，请等待任务完成再关闭 OneUp");
    });
    const unsubscribe = listen<Progress>(
      "oneup://update-progress",
      ({ payload: p }) => {
        meter.observe(p, performance.now());
        progress((old) => ({ ...old, [p.id]: p }));
      },
    ).catch((err) => {
      warn(true);
      say("无法接收更新进度 · " + String(err), true);
      return () => {};
    });
    return () => {
      void closing.then((stop) => stop());
      void unsubscribe.then((stop) => stop());
    };
  }, []);
  useLayoutEffect(() => {
    const dark = matchMedia("(prefers-color-scheme: dark)");
    let revision = 0;
    const apply = () => {
      const request = ++revision;
      const resolved =
        mode === "system" ? (dark.matches ? "dark" : "light") : mode;
      document.documentElement.dataset.theme = resolved;
      // On return to system mode WebView2 may briefly report the old override.
      void api.windowTheme(resolved, mode === "system").then((native) => {
        if (request === revision && native && native !== resolved)
          document.documentElement.dataset.theme = native;
      });
    };
    apply();
    localStorage.setItem("theme", mode);
    if (mode === "system") dark.addEventListener("change", apply);
    return () => {
      revision++;
      dark.removeEventListener("change", apply);
    };
  }, [mode]);
  const apps = data.apps;
  const updates = apps.filter(ready);
  const count = (i: number) =>
    apps.filter((r) => matches(r, events[r.binding.id], i)).length;
  const ignoredTab = filters.length;
  const selectedTab =
    (tab === 2 && !count(2)) || (tab === ignoredTab && !data.ignored.length)
      ? 0
      : tab;
  const ignored = data.ignored.filter((path) =>
    path.toLowerCase().includes(query.trim().toLowerCase()),
  );
  const rows = apps
    .filter(
      (r) =>
        matches(r, events[r.binding.id], selectedTab) &&
        [r.binding.name, r.binding.repository]
          .join(" ")
          .toLowerCase()
          .includes(query.trim().toLowerCase()),
    )
    .sort((a, b) => Number(ready(b)) - Number(ready(a)));
  const { picked, targets, unverified } = selection(rows, selected, updates);
  const checkSelf = () =>
    run("检查 OneUp 更新", async () => {
      const info = await api.checkSelf();
      if (!info.update_available)
        return "当前已是最新版本 v" + info.current_version;
      offer(info);
    });
  const closeNotes = () => {
    if (data.settings.last_seen_app_version === version) {
      showNotes(false);
      return;
    }
    void run("保存", async () => {
      const settings = { ...data.settings, last_seen_app_version: version };
      await api.settings(settings);
      set((old) => ({ ...old, settings }));
      showNotes(false);
    });
  };
  const current = apps.find((r) => r.binding.id === drawer);
  const disabled = !!busy;
  const setInstallerMode = (
    installer_mode: Bootstrap["settings"]["installer_mode"],
  ) => {
    const previous = data.settings;
    if (installer_mode === previous.installer_mode) return;
    void run("保存设置", async () => {
      const settings = { ...previous, installer_mode };
      set((old) => ({ ...old, settings }));
      try {
        await api.settings(settings);
      } catch {
        set((old) => ({ ...old, settings: previous }));
        say("安装方式未能保存，请重试", true);
      }
    });
  };
  const unmatched = candidates.filter(({ report: r }) =>
    [r.app.name, r.app.executable]
      .join(" ")
      .toLowerCase()
      .includes(unmatchedQuery.trim().toLowerCase()),
  );
  const scan = () =>
    run("扫描本机", async () => {
      const res = await api.scan();
      rate(res.quota);
      inbox(res.items);
      searchUnmatched("");
      const fresh = await api.boot();
      set(fresh);
      filter(0);
      search("");
      const n = fresh.apps.length - apps.length;
      return n > 0
        ? "已添加 " + n + " 款软件，请核对 GitHub 仓库"
        : "扫描完成，未发现新的匹配软件";
    });
  const restore = (path: string) =>
    run("恢复", async () => {
      await api.ignore(path, true);
      setToasts((old) => old.filter((t) => t.undoPath !== path));
      const fresh = await api.boot();
      set(fresh);
      if (!fresh.ignored.length && tab === ignoredTab) filter(0);
      return fresh.apps.some((r) => r.binding.executable === path)
        ? "已恢复软件"
        : "已取消忽略，下次扫描时可见";
    });
  const ignore = (path: string, name: string) =>
    run("忽略", async () => {
      await api.ignore(path);
      inbox((old) => old.filter((c) => c.report.app.executable !== path));
      await refresh();
      say("已忽略 " + name, false, path);
    });
  const verify = (items: Row[]) =>
    run("确认", async () => {
      await api.verify(items.map((r) => r.binding.id));
      choose([]);
      await refresh();
      say(
        items.length === 1
          ? "已确认 " + items[0].binding.name
          : "已确认 " + items.length + " 款软件",
        false,
        undefined,
        items.length,
      );
    });
  const check = (id?: string) =>
    run(id === undefined ? "检查更新" : "检查 " + id, async () => {
      const r = await api.check(id);
      rate(r.quota);
      set((old) => ({
        ...old,
        apps: old.apps.map(
          (a) => r.items.find((i) => i.binding.id === a.binding.id) ?? a,
        ),
      }));
      progress((old) =>
        Object.fromEntries(
          Object.entries(old).filter(([key]) => id && id !== key),
        ),
      );
      if (id !== undefined) {
        const row = r.items[0];
        if (row.report.error)
          throw new Error(
            row.binding.name + " 检查失败 · " + reason(row.report.error),
          );
        return "已检查 " + row.binding.name;
      }
      checked(
        new Date().toLocaleTimeString("zh-CN", {
          hour: "2-digit",
          minute: "2-digit",
        }),
      );
      return "检查完成，" + r.items.filter(ready).length + " 项可更新";
    });
  const start = (items: Row[]) =>
    run("更新", async () => {
      const targets = items.map(({ binding: b, report: r }) => ({
        id: b.id,
        tag: r.latest!,
        asset: r.matched_asset!,
      }));
      const ids = items
        .filter((r) => !r.binding.verified)
        .map((r) => r.binding.id);
      choose([]);
      confirmRows([]);
      select("");
      if (ids.length) await api.verify(ids);
      const apply = (items: Progress[]) => {
        for (const item of items) meter.observe(item, performance.now());
        progress((old) => ({
          ...old,
          ...Object.fromEntries(items.map((e) => [e.id, e])),
        }));
      };
      apply(targets.map(({ id }) => ({ id, stage: "Queued" })));
      try {
        const results = await api.start(targets);
        apply(results);
        say(
          summary(
            results,
            items.length === 1 ? items[0].binding.name : undefined,
          ),
          results.some((e) => e.stage !== "Completed" || !!e.warning),
        );
      } catch (e) {
        const failures = targets.map(({ id }): Progress => ({
          id,
          stage: "Failed",
          reason: String(e),
        }));
        apply(failures);
        say(summary(failures), true);
      } finally {
        const fresh = await api.list();
        set((old) => ({ ...old, apps: fresh }));
      }
    });
  const update = (items: Row[]) => {
    const targets = items.filter(ready);
    if (!targets.length) return;
    if (targets.some((r) => !r.binding.verified)) confirmRows(targets);
    else void start(targets);
  };
  const editRow = (id: string) => {
    confirmRows([]);
    select("");
    modal({ id });
  };
  const bind = async (b: Binding, id?: string) => {
    await api.bind(b, id);
    if (id)
      progress((old) =>
        Object.fromEntries(Object.entries(old).filter(([key]) => key !== id)),
      );
    modal(undefined);
    await refresh();
    inbox((old) => old.filter((c) => c.report.app.executable !== b.path));
    if (!id) {
      go(0);
      search("");
      filter(0);
    }

    return id ? "已保存 " + b.name + " 的设置" : "已添加 " + b.name;
  };
  return (
    <div className="shell">
      <aside>
        <div className="brand">
          <img width={39} height={39} src="/oneup.svg" alt="" />
          <div>
            OneUp<small>One Updater Is All You Need</small>
          </div>
        </div>
        <nav>
          {sections.map((name, i) => {
            const Icon = icons[i];
            return (
              <button
                key={name}
                aria-current={page === i ? "page" : undefined}
                onClick={() => go(i)}
              >
                <Icon size={18} />
                {name}
                {i === 0 && updates.length > 0 && <b>{updates.length}</b>}
              </button>
            );
          })}
        </nav>
        <footer>
          <InstallModePicker
            value={data.settings.installer_mode}
            disabled={disabled || !loaded}
            onChange={setInstallerMode}
          />
          <div className="theme">
            {[Monitor, Sun, Moon].map((Icon, i) => {
              const value = themes[i];
              const name = ["跟随系统", "浅色", "深色"][i];
              return (
                <button
                  key={value}
                  title={name}
                  aria-label={name}
                  aria-pressed={mode === value}
                  onClick={() => theme(value)}
                >
                  <Icon size={16} />
                </button>
              );
            })}
          </div>
          <button
            className="quota"
            title="匿名访问每小时限查 60 次（整点自动恢复）；点击前往设置配置免费 GitHub Token 可提升至 5000 次/小时"
            onClick={() => {
              go(1);
              requestAnimationFrame(() => {
                const el = document.getElementById("github-token");
                el?.focus();
                el?.scrollIntoView({ behavior: "smooth", block: "center" });
              });
            }}
          >
            <GitBranch size={15} />
            {quota.remaining != null
              ? "GitHub 剩余 " +
                quota.remaining +
                (quota.limit ? "/" + quota.limit : "")
              : data.token_saved
                ? "已设置令牌"
                : "GitHub · 未检查"}
            <i
              className={
                quota.remaining === 0
                  ? "low"
                  : quota.remaining != null || data.token_saved
                    ? "good"
                    : ""
              }
            />
          </button>
          <button
            disabled={disabled}
            className="version ghost"
            title="检查 OneUp 更新"
            onClick={checkSelf}
          >
            OneUp <code>v{version}</code>
            <RefreshCw
              size={12}
              className={busy === "检查 OneUp 更新" ? "animate-spin" : ""}
            />
          </button>
        </footer>
      </aside>
      <main key={page}>
        <header>
          <div>
            <h1>{sections[page]}</h1>
            <p>
              {page === 0
                ? apps.length + " 款软件" + (time ? " · 最近检查 " + time : "")
                : "管理下载、扫描与网络连接"}
            </p>
          </div>
          {page === 0 && (
            <div className="actions">
              {picked.length ? (
                <>
                  <button className="link" onClick={() => choose([])}>
                    取消选择
                  </button>
                  {!!unverified.length && (
                    <button
                      disabled={disabled}
                      onClick={() => verify(unverified)}
                    >
                      批量确认 ({unverified.length})
                    </button>
                  )}
                </>
              ) : (
                <>
                  <button disabled={disabled} onClick={scan}>
                    <ScanLine />
                    扫描本机
                  </button>
                  <button
                    disabled={disabled || !apps.length}
                    onClick={() => check()}
                  >
                    <RefreshCw
                      className={busy === "检查更新" ? "animate-spin" : ""}
                    />
                    检查更新
                  </button>
                </>
              )}
              <button
                className={targets.length ? "primary" : ""}
                disabled={disabled || !targets.length}
                onClick={() => update(targets)}
              >
                <ArrowUp />
                {picked.length ? "更新已选" : "全部更新"} ({targets.length})
              </button>
              <button disabled={disabled} onClick={() => modal({})}>
                <Plus />
                手动添加
              </button>
            </div>
          )}
        </header>
        {!loaded ? (
          <div className="empty">
            {error ? (
              <button onClick={() => run("加载", refresh)}>重新加载</button>
            ) : (
              <LoaderCircle className="animate-spin" />
            )}
          </div>
        ) : page === 0 ? (
          <>
            <div className="tools">
              <div className="tabs">
                {filters.map((label, i) =>
                  i === 2 && !count(i) ? null : (
                    <button
                      key={label}
                      aria-pressed={selectedTab === i}
                      onClick={() => {
                        choose([]);
                        filter(i);
                      }}
                    >
                      {label} <span>{count(i)}</span>
                    </button>
                  ),
                )}
                {!!data.ignored.length && (
                  <button
                    aria-pressed={selectedTab === ignoredTab}
                    onClick={() => {
                      choose([]);
                      filter(ignoredTab);
                    }}
                  >
                    已忽略 <span>({data.ignored.length})</span>
                  </button>
                )}
              </div>
              <label className="search">
                <Search />
                <input
                  aria-label="搜索软件或仓库"
                  placeholder="搜索软件或仓库"
                  value={query}
                  onChange={(e) => {
                    choose([]);
                    search(e.target.value);
                  }}
                />
                {query && (
                  <button aria-label="清空搜索" onClick={() => search("")}>
                    <X />
                  </button>
                )}
              </label>
            </div>
            {selectedTab === ignoredTab ? (
              <div className="panel">
                {ignored.map((path) => (
                  <div key={path} className="between path">
                    <div className="min-w-0">
                      <strong>{path.split(/[\\/]/).pop()}</strong>
                      <small>{path}</small>
                    </div>
                    <button
                      className="small"
                      disabled={disabled}
                      onClick={() => restore(path)}
                    >
                      恢复
                    </button>
                  </div>
                ))}
                {!ignored.length && <p>没有符合条件的软件</p>}
              </div>
            ) : !apps.length && !candidates.length ? (
              <div className="welcome">
                <WelcomeArt />
                <h2>把软件更新放在一起</h2>
                <p>扫描本机软件，或手动添加来自 GitHub 的项目。</p>
                <div className="actions">
                  <button
                    className="primary"
                    disabled={disabled}
                    onClick={scan}
                  >
                    <ScanLine />
                    扫描本机
                  </button>
                  <button disabled={disabled} onClick={() => modal({})}>
                    <Plus />
                    手动添加软件
                  </button>
                </div>
                <small>新发现的软件会先请你核对，确认后才会更新。</small>
              </div>
            ) : !rows.length ? (
              <p className="py-6 text-center">
                {apps.length
                  ? "没有符合条件的软件"
                  : "暂未匹配到软件，可在下方手动关联仓库。"}
              </p>
            ) : (
              <div className="panel list">
                <div className="gridrow legend">
                  <input
                    className="pick"
                    type="checkbox"
                    aria-label="全选当前列表"
                    onClick={(e) => e.stopPropagation()}
                    checked={picked.length === rows.length}
                    ref={(el) => {
                      if (el)
                        el.indeterminate =
                          picked.length > 0 && picked.length < rows.length;
                    }}
                    onChange={(e) =>
                      choose(
                        e.target.checked ? rows.map((r) => r.binding.id) : [],
                      )
                    }
                  />
                  <span>软件 / GitHub 仓库</span>
                  <span>本地版本 / 最新版本</span>
                  <span>状态</span>
                  <span>操作</span>
                </div>
                {rows.map((r) => {
                  const { binding: b, report: t } = r;
                  const event = lastEvent(r, events[b.id]);
                  const detail = event?.reason || event?.warning || t.error;
                  const stale = event?.stage === "PlanChanged";
                  return (
                    <article
                      className="item"
                      onClick={(e) => {
                        if (!(e.target as Element).closest("button"))
                          select(b.id);
                      }}
                      key={b.id}
                    >
                      <div className="gridrow">
                        <input
                          type="checkbox"
                          className="pick"
                          aria-label={"选择 " + b.name}
                          checked={selected.includes(b.id)}
                          onClick={(e) => e.stopPropagation()}
                          onChange={(e) =>
                            choose(
                              e.target.checked
                                ? [...selected, b.id]
                                : selected.filter((id) => id !== b.id),
                            )
                          }
                        />
                        <div className="identity" title={b.repository}>
                          <Tile name={b.name} src={images[imageKey(b)]} />
                          <span>
                            <span className="nameplate">
                              <strong>{b.name}</strong>
                              {!b.verified && (
                                <span className="fresh">新发现</span>
                              )}
                            </span>
                            <small>{b.repository}</small>
                          </span>
                        </div>
                        <div>
                          <div className="versions">
                            <code>
                              {t.local?.normalized ??
                                b.last_known_version ??
                                "未知"}
                              {!t.local && b.last_known_version
                                ? "（上次）"
                                : ""}
                            </code>
                            {ready(r) && (
                              <>
                                <ArrowRight size={13} />
                                <code className="accent">{t.latest}</code>
                              </>
                            )}
                          </div>
                          <small>{modes[b.mode]}</small>
                        </div>
                        <Status speed={rates[b.id]} row={r} event={event} />
                        <div className="actions">
                          {!b.verified ? (
                            <>
                              <button
                                className="small tint"
                                disabled={disabled}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  verify([r]);
                                }}
                              >
                                <Check />
                                确认
                              </button>
                              <button
                                className="small ghost"
                                disabled={disabled}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  ignore(b.executable, b.name);
                                }}
                              >
                                忽略
                              </button>
                            </>
                          ) : ready(r) ? (
                            <button
                              className="small tint"
                              disabled={disabled}
                              onClick={(e) => {
                                e.stopPropagation();
                                update([r]);
                              }}
                            >
                              {failed(event) ? "重试" : "更新"}
                            </button>
                          ) : t.error || failed(event) ? (
                            <button
                              className="small"
                              disabled={disabled}
                              onClick={(e) => {
                                e.stopPropagation();
                                check(b.id);
                              }}
                            >
                              重试
                            </button>
                          ) : null}
                          <button
                            className="icon ghost"
                            onClick={(e) => {
                              e.stopPropagation();
                              select(b.id);
                            }}
                            aria-label={"查看 " + b.name + " 详情"}
                          >
                            <ChevronRight />
                          </button>
                        </div>
                      </div>
                      {detail && (
                        <div
                          className={
                            "row-reason " +
                            (stale || event?.warning ? "amber" : "danger")
                          }
                        >
                          <span>
                            {reason(detail)}
                            {stale &&
                              event.new_asset &&
                              " · " + event.new_asset}
                          </span>
                        </div>
                      )}
                    </article>
                  );
                })}
              </div>
            )}
            {selectedTab !== ignoredTab && !!candidates.length && (
              <details className="unmatched">
                <summary>
                  未匹配到 GitHub 的本机软件 ({candidates.length})
                </summary>
                <label className="search">
                  <Search />
                  <input
                    value={unmatchedQuery}
                    onChange={(e) => searchUnmatched(e.target.value)}
                    placeholder="搜索本机软件"
                  />
                </label>
                {!unmatched.length && <p>没有符合条件的软件</p>}
                {unmatched.map(({ report: r }) => (
                  <div className="candidate" key={r.app.executable}>
                    <div className="min-w-0 flex-1">
                      <strong>{r.app.name}</strong>
                      <p title={r.app.executable}>{r.app.executable}</p>
                    </div>
                    <button
                      className="small"
                      disabled={disabled}
                      onClick={() =>
                        modal({
                          initial: {
                            name: r.app.name,
                            path: r.app.executable,
                            mode: r.app.mode,
                            repository: r.repository ?? "",
                          },
                        })
                      }
                    >
                      手动关联仓库
                    </button>
                    <button
                      className="small ghost"
                      disabled={disabled}
                      onClick={() => ignore(r.app.executable, r.app.name)}
                    >
                      不再显示
                    </button>
                  </div>
                ))}
              </details>
            )}
          </>
        ) : (
          <SettingsPage
            checkSelf={checkSelf}
            setInstallerMode={setInstallerMode}
            showNotes={() => showNotes(true)}
            {...{ data, run, rate, refresh, disabled }}
            onImport={() => {
              inbox([]);
              progress({});
              filter(0);
            }}
          />
        )}
      </main>
      {!!pending.length && (
        <Overlay
          title="首次更新，请核对软件来源"
          onClose={() => confirmRows([])}
        >
          <div className="drawerbody">
            <p>
              请确认下列软件与 GitHub 仓库相符。确认后将开始更新本次选择的{" "}
              {pending.length} 款软件。
            </p>
            {pending
              .filter((r) => !r.binding.verified)
              .map(({ binding: b, report: r }) => (
                <section key={b.id} className="panel info">
                  <dt>软件</dt>
                  <dd>
                    <strong>{b.name}</strong> · {r.latest}
                  </dd>
                  <dt>本机路径</dt>
                  <dd>
                    <code>{b.executable}</code>
                  </dd>
                  <dt>GitHub</dt>
                  <dd>
                    <button
                      className="link"
                      onClick={() =>
                        run("打开仓库", () =>
                          api.external("https://github.com/" + b.repository),
                        )
                      }
                    >
                      {b.repository}
                    </button>
                  </dd>
                  <dt>安装包</dt>
                  <dd>
                    <code>{r.matched_asset}</code>
                  </dd>
                  <div />
                  <button
                    className="link justify-self-start"
                    onClick={() => editRow(b.id)}
                  >
                    编辑信息
                  </button>
                </section>
              ))}
            <div className="actions justify-end">
              <button onClick={() => confirmRows([])}>取消</button>
              <button
                disabled={disabled}
                className="primary"
                onClick={() => start(pending)}
              >
                确认无误并开始更新
              </button>
            </div>
          </div>
        </Overlay>
      )}
      {current && !edit && !pending.length && (
        <Details
          checking={busy === "检查 " + drawer}
          icon={
            <Tile
              name={current.binding.name}
              src={images[imageKey(current.binding)]}
            />
          }
          key={current.binding.id}
          row={current}
          event={lastEvent(current, events[drawer])}
          onClose={() => select("")}
          onEdit={() => editRow(drawer)}
          onCheck={() => check(drawer)}
          onUpdate={() => update([current])}
          onRollback={async () => {
            progress((old) =>
              Object.fromEntries(
                Object.entries(old).filter(([id]) => id !== drawer),
              ),
            );
            await refresh();
          }}
          onSave={(b) => run("保存", () => bind(b, drawer))}
          onRemove={() =>
            run("移除", async () => {
              await api.remove(drawer);
              select("");
              await refresh();
              return "已从列表移除，软件仍保留在本机";
            })
          }
          {...{ disabled, run }}
        />
      )}
      {edit && (
        <Editor
          {...edit}
          row={apps.find((r) => r.binding.id === edit.id)}
          onClose={() => modal(undefined)}
          onSave={(b) => run("保存", () => bind(b, edit.id))}
          {...{ disabled, run }}
        />
      )}
      {notes && (
        <Overlay
          title={"OneUp v" + version + " 更新了什么"}
          onClose={closeNotes}
        >
          <div className="drawerbody">
            <ul className="highlights">
              {highlights.map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
            <div className="between">
              <button
                className="link"
                onClick={() =>
                  run("打开 GitHub", () =>
                    api.external(
                      "https://github.com/york1228/OneUp/releases/tag/v" +
                        version,
                    ),
                  )
                }
              >
                在 GitHub 查看发布说明 ↗
              </button>
              <button
                disabled={disabled}
                className="primary"
                onClick={closeNotes}
              >
                我知道了
              </button>
            </div>
          </div>
        </Overlay>
      )}
      {upgrade && (
        <Overlay
          title={"发现 OneUp v" + upgrade.latest_version}
          onClose={() => {
            if (!disabled) offer(undefined);
          }}
        >
          <div className="drawerbody">
            <div className="markdown mb-5">
              <ReleaseBody
                repo="https://github.com/york1228/OneUp"
                notes={upgrade.release_notes || "此版本没有发布说明。"}
                open={(href) => run("打开链接", () => api.external(href))}
              />
            </div>
            <div className="between">
              <button
                className="link"
                onClick={() =>
                  run("打开 GitHub", () => api.external(upgrade.release_url))
                }
              >
                查看发布页 ↗
              </button>
              {upgrade.download_url && upgrade.checksum_url ? (
                <button
                  disabled={disabled}
                  className="primary"
                  onClick={() =>
                    run("升级", () => api.installSelf(upgrade.latest_version))
                  }
                >
                  {busy === "升级" ? "正在下载并校验…" : "立即下载并升级"}
                </button>
              ) : (
                <span>安装包或校验文件尚未发布</span>
              )}
            </div>
          </div>
        </Overlay>
      )}
      <div className="toast-stack">
        {toasts.map((item) => (
          <ToastItem
            key={item.id}
            item={item}
            disabled={disabled}
            restore={restore}
            dismiss={() =>
              setToasts((old) => old.filter((t) => t.id !== item.id))
            }
          />
        ))}
      </div>
    </div>
  );
}
