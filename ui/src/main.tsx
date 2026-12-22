import { useEffect, useRef, useState } from "react";
import { version } from "../package.json";
import { createRoot } from "react-dom/client";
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
import { ready, matches, failed, lastEvent, summary, reason } from "./state";
import { Details, Editor, Overlay } from "./overlays";
import { SettingsPage } from "./settings";
import { WelcomeArt } from "./welcome";
import "./style.css";

const empty: Bootstrap = {
  apps: [],
  ignored: [],
  settings: {
    scan_roots: [],
    exclude_patterns: [],
    proxy: "System",
    download_cache_dir: null,
    auto_clean_downloads: true,
  },
  token_saved: false,
};
const icons = [CloudDownload, Settings2];
function Status({ row, event }: { row: Row; event?: Progress }) {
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
  const pct = event.total_bytes
    ? Math.round(((event.downloaded_bytes ?? 0) * 100) / event.total_bytes)
    : null;
  return (
    <div className={"stage " + color}>
      {stages[event.stage]} {pct != null && pct + "%"}
      {active(event) && <progress max={100} value={pct ?? undefined} />}
    </div>
  );
}
function Tile({ name }: { name: string }) {
  return (
    <span className={"tile color" + (name.charCodeAt(0) % 5)}>
      {name.slice(0, 1).toUpperCase()}
    </span>
  );
}
type Edit = { id?: string; initial?: Partial<Binding> };
function App() {
  const [data, set] = useState(empty),
    [page, go] = useState(0),
    [query, search] = useState(""),
    [tab, filter] = useState(0);
  const [quota, rate] = useState<Quota>({ remaining: null, limit: null });
  const [busy, mark] = useState(""),
    [error, warn] = useState(false),
    [message, say] = useState("");
  const [loaded, load] = useState(false),
    [time, checked] = useState(""),
    [pending, confirmRows] = useState<Row[]>([]),
    [unmatchedQuery, searchUnmatched] = useState(""),
    [notice, setNotice] = useState<Progress[]>([]);
  const [mode, theme] = useState(localStorage.theme ?? "system");
  const [candidates, inbox] = useState<Candidate[]>([]),
    [events, progress] = useState<Record<string, Progress>>({});
  const [drawer, select] = useState(""),
    [edit, modal] = useState<Edit>();
  const lock = useRef(false);
  const run: Run = async (label, fn) => {
    if (lock.current) return;
    lock.current = true;
    mark(label);
    say("");
    if (label === "更新" || label === "检查更新") setNotice([]);
    try {
      const msg = await fn();
      if (msg) {
        warn(false);
        say(msg);
      }
    } catch (e) {
      warn(true);
      say(String(e));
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
    void run("加载", refresh);
    const closing = listen("oneup://busy", () => {
      warn(false);
      say("正在更新，请等待任务完成再关闭 OneUp");
    });
    const unsubscribe = listen<Progress>(
      "oneup://update-progress",
      ({ payload: p }) => progress((old) => ({ ...old, [p.id]: p })),
    ).catch((err) => {
      warn(true);
      say("无法接收更新进度 · " + String(err));
      return () => {};
    });
    return () => {
      void closing.then((stop) => stop());
      void unsubscribe.then((stop) => stop());
    };
  }, []);
  useEffect(() => {
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      document.documentElement.dataset.theme =
        mode === "system" ? (dark.matches ? "dark" : "light") : mode;
    };
    apply();
    localStorage.theme = mode;
    dark.addEventListener("change", apply);
    return () => dark.removeEventListener("change", apply);
  }, [mode]);
  useEffect(() => {
    if (message && !error) {
      const id = setTimeout(() => say(""), 4000);
      return () => clearTimeout(id);
    }
  }, [message, error]);
  const apps = data.apps;
  const updates = apps.filter(ready);
  const count = (i: number) =>
    apps.filter((r) => matches(r, events[r.binding.id], i)).length;
  const selectedTab = tab === 2 && !count(2) ? 0 : tab;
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
  const current = apps.find((r) => r.binding.id === drawer);
  const disabled = !!busy;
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
  const ignore = (path: string) =>
    run("忽略", async () => {
      await api.ignore(path);
      inbox((old) => old.filter((c) => c.report.app.executable !== path));
      await refresh();
      return "已忽略，可在设置中恢复";
    });
  const verify = (id: string) =>
    run("确认", async () => {
      await api.verify([id]);
      await refresh();
      return "已确认软件来源";
    });
  const check = (id?: string) =>
    run("检查更新", async () => {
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
      confirmRows([]);
      select("");
      if (ids.length) await api.verify(ids);
      const apply = (items: Progress[]) =>
        progress((old) => ({
          ...old,
          ...Object.fromEntries(items.map((e) => [e.id, e])),
        }));
      apply(targets.map(({ id }) => ({ id, stage: "Queued" })));
      try {
        const results = await api.start(targets);
        apply(results);
        setNotice(results);
      } catch (e) {
        const failures = targets.map(({ id }): Progress => ({
          id,
          stage: "Failed",
          reason: String(e),
        }));
        apply(failures);
        setNotice(failures);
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
    select(id);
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

    return id ? "关联已保存" : "已添加 " + b.name;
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
          <div className="theme">
            {[Monitor, Sun, Moon].map((Icon, i) => {
              const value = ["system", "light", "dark"][i];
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
          <button className="quota" onClick={() => go(1)}>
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
          <div className="version">
            OneUp <code>v{version}</code>
          </div>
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
              <button
                className={updates.length ? "primary" : ""}
                disabled={disabled || !updates.length}
                onClick={() => update(updates)}
              >
                <ArrowUp />
                全部更新 ({updates.length})
              </button>
              <button disabled={disabled} onClick={() => modal({})}>
                <Plus />
                手动添加
              </button>
            </div>
          )}
        </header>
        {page === 0 && !!notice.length && (
          <div
            role="status"
            className={
              "banner " +
              (notice.some(failed)
                ? "danger"
                : notice.some((e) => e.stage === "PlanChanged" || e.warning)
                  ? "amber"
                  : "saved")
            }
          >
            {notice.every((e) => e.stage === "Completed" && !e.warning) ? (
              <CircleCheck />
            ) : (
              <CircleAlert />
            )}
            <span>{summary(notice)}</span>
            <button
              className="icon ghost"
              aria-label="关闭更新提示"
              onClick={() => setNotice([])}
            >
              <X />
            </button>
          </div>
        )}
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
                      onClick={() => filter(i)}
                    >
                      {label} <span>{count(i)}</span>
                    </button>
                  ),
                )}
              </div>
              <label className="search">
                <Search />
                <input
                  aria-label="搜索软件或仓库"
                  placeholder="搜索软件或仓库"
                  value={query}
                  onChange={(e) => search(e.target.value)}
                />
                {query && (
                  <button aria-label="清空搜索" onClick={() => search("")}>
                    <X />
                  </button>
                )}
              </label>
            </div>
            {!apps.length && !candidates.length ? (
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
                    <article className="item" key={b.id}>
                      <div className="gridrow">
                        <button
                          className="identity"
                          onClick={() => select(b.id)}
                          title={b.repository}
                        >
                          <Tile name={b.name} />
                          <span>
                            <strong>{b.name}</strong>
                            <small>{b.repository}</small>
                          </span>
                        </button>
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
                            <ArrowRight size={13} />
                            <code className={ready(r) ? "accent" : ""}>
                              {t.latest ?? "—"}
                            </code>
                          </div>
                          <small>{modes[b.mode]}</small>
                        </div>
                        <Status row={r} event={event} />
                        <div className="actions">
                          {ready(r) ? (
                            <button
                              className="small tint"
                              disabled={disabled}
                              onClick={() => update([r])}
                            >
                              {failed(event) ? "重试" : "更新"}
                            </button>
                          ) : t.error || failed(event) ? (
                            <button
                              className="small"
                              disabled={disabled}
                              onClick={() => check(b.id)}
                            >
                              重试
                            </button>
                          ) : null}
                          <button
                            className="icon ghost"
                            onClick={() => select(b.id)}
                            aria-label={"查看 " + b.name + " 详情"}
                          >
                            <ChevronRight />
                          </button>
                        </div>
                      </div>
                      {!b.verified && (
                        <div className="review">
                          <span>新发现 · 请核对</span>
                          <button
                            className="small tint"
                            disabled={disabled}
                            onClick={() => verify(b.id)}
                          >
                            <Check />
                            确认
                          </button>
                          <button
                            className="small ghost"
                            disabled={disabled}
                            onClick={() => editRow(b.id)}
                          >
                            改绑
                          </button>
                          <button
                            className="small ghost"
                            disabled={disabled}
                            onClick={() => ignore(b.executable)}
                          >
                            忽略
                          </button>
                        </div>
                      )}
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
                          <button className="link" onClick={() => select(b.id)}>
                            查看详情
                          </button>
                        </div>
                      )}
                    </article>
                  );
                })}
              </div>
            )}
            {!!candidates.length && (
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
                      onClick={() => ignore(r.app.executable)}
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
                    修改关联仓库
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
          key={current.binding.id}
          row={current}
          event={lastEvent(current, events[drawer])}
          onClose={() => select("")}
          onEdit={() => modal({ id: drawer })}
          onCheck={() => check(drawer)}
          onUpdate={() => update([current])}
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
          row={edit.id ? current : undefined}
          onClose={() => modal(undefined)}
          onSave={(b) => run("保存", () => bind(b, edit.id))}
          {...{ disabled, run }}
        />
      )}
      {(busy || message) && (
        <div
          role="status"
          className={"notice " + (error && !busy ? "problem" : "")}
        >
          {busy ? (
            <LoaderCircle className="animate-spin" />
          ) : error ? (
            <CircleAlert />
          ) : (
            <CircleCheck />
          )}
          <span>{busy ? message || busy + "中…" : message}</span>
          {!busy && (
            <button aria-label="关闭提示" onClick={() => say("")}>
              <X />
            </button>
          )}
        </div>
      )}
    </div>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
