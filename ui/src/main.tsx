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
  Compass,
  Link2,
  LoaderCircle,
  Monitor,
  Moon,
  Plus,
  RefreshCw,
  ScanLine,
  Search,
  Settings2,
  Sparkles,
  Sun,
  X,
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
  type SkillView,
} from "./api";
import { modes, sections, filters, stages, statuses } from "./zh";
import {
  abnormal,
  isAgentCli,
  selection,
  held,
  totals,
  checkSummary,
  ready,
  matches,
  failed,
  lastEvent,
  summary,
  reason,
} from "./state";
import {
  ReleaseBody,
  Details,
  Editor,
  Overlay,
  useAnimatedPresence,
} from "./overlays";
import { SettingsPage } from "./settings";
import {
  SkillDrawer,
  SkillsPage,
  safeUpdatableSkills,
} from "./SkillsPage";
import { InstallModePicker } from "./InstallModePicker";
import { WelcomeArt } from "./welcome";
import {
  highlights,
  shouldShowNotes,
  shouldShowOnboarding,
} from "./releaseNotes";
import { OnboardingModal, PREFILLED_TOKEN_URL } from "./onboarding";
import type { SelfUpdate } from "./api";
import { enqueue, countdown, type Toast } from "./toast";
import {
  canUseFiles,
  canCheck,
  isMissingChecksum,
  packageLabel,
  needsPackage,
  waitText,
} from "./checks";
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
const icons = [CloudDownload, Sparkles, Settings2];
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
  paused,
  reviewing,
  row,
  event,
  speed,
}: {
  row: Row;
  event?: Progress;
  speed?: string;
  paused: boolean;
  reviewing: boolean;
}) {
  const state = row.report.status;
  if (row.binding.watch && !row.report.error) {
    const w = row.binding.watch;
    if (!w.latest_version) return <span className="status">等待首次发布</span>;
    return w.latest_version === w.seen_version ? (
      <span className="status g2">
        <Check size={12} />
        已最新
      </span>
    ) : (
      <span className="status g1">有新发布 {w.latest_version}</span>
    );
  }
  const color = failed(event)
    ? "danger"
    : event?.stage === "PlanChanged"
      ? "amber"
      : event?.stage === "Completed"
        ? "saved"
        : "";
  if (!event) {
    const isLatest = !held(row) && !abnormal(row, event) && state === "Current";
    const isSoftWarning =
      !held(row) &&
      (isMissingChecksum(row.report.error) ||
        (state === "UpdateAvailable" &&
          !row.report.matched_asset &&
          !!row.report.error) ||
        (!row.binding.verified && /SHA-256|校验/.test(row.report.error ?? "")));
    return (
      <span
        className={
          "status " +
          (ready(row)
            ? "g1"
            : isLatest || matches(row, event, 3)
              ? "g2"
              : isSoftWarning
                ? "g4"
                : matches(row, event, 4)
                  ? "g3"
                  : "")
        }
      >
        {isLatest ? (
          <Check size={12} strokeWidth={2.5} aria-hidden="true" />
        ) : (
          <i />
        )}
        {held(row)
          ? row.check_state === "Deferred"
            ? "未检查"
            : paused
              ? "检查暂停"
              : "可重新检查"
          : row.version_only || state === "UpdateAvailable"
            ? packageLabel(row, paused, reviewing)
            : row.check_state === "Cached" && state === "Current"
              ? "最新版"
              : statuses[state]}
      </span>
    );
  }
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
type Edit = {
  id?: string;
  initial?: Partial<Binding>;
  tab?: "github" | "manual";
};
export function App() {
  const [data, set] = useState(empty),
    [page, go] = useState(0),
    [query, search] = useState(""),
    [tab, filter] = useState(0);
  const [quota, rate] = useState<Quota>({ remaining: null, limit: null });
  const [now, setNow] = useState(() => Date.now() / 1000);
  const wait = Math.max(0, (quota.retry_at ?? 0) - now);
  const paused = wait > 0;
  useEffect(() => {
    if (!quota.retry_at) return;
    setNow(Date.now() / 1000);
    if (!paused) return;
    const timer = setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => clearInterval(timer);
  }, [quota.retry_at, paused]);
  const [busy, mark] = useState(""),
    [skillsBusy, markSkills] = useState(""),
    [settingsBusy, markSettings] = useState(""),
    [error, warn] = useState(false),
    [toasts, setToasts] = useState<Toast[]>([]);
  const serial = useRef(0);
  const [selected, choose] = useState<string[]>([]);
  const [notes, showNotes] = useState(false);
  const [onboarding, showOnboarding] = useState(false);
  const [upgrade, offer] = useState<SelfUpdate>();
  const [images, storeImages] = useState<Record<string, string | null>>({});
  const imageKey = (b: Row["binding"]) =>
    JSON.stringify([b.id, b.repository, b.executable]);
  const fetched = useRef(new Set<string>());
  useEffect(() => {
    const queue = data.apps
      .map((a) => a.binding)
      .filter((b) => !b.watch && !fetched.current.has(imageKey(b)));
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
    [edit, modal] = useState<Edit>(),
    [skills, setSkills] = useState<SkillView[]>([]),
    [skillDrawer, setSkillDrawer] = useState("");
  const refreshSkills = async () => {
    try {
      const list = await api.listSkills();
      setSkills(list);
    } catch {
      // Keep UI responsive when skills haven't been scanned yet.
    }
  };
  const skillUpdatesCount = safeUpdatableSkills(skills).length;
  const lock = useRef(false);
  const skillsLock = useRef(false);
  const settingsLock = useRef(false);
  const makeRunner =
    (
      domainLock: React.MutableRefObject<boolean>,
      setDomainBusy: (label: string) => void,
    ): Run =>
    async (label, fn) => {
      if (domainLock.current) return;
      domainLock.current = true;
      setDomainBusy(label);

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
        if (
          isTauri() &&
          ["更新", "检查 OneUp 更新", "升级", "连接 GitHub", "回退"].includes(
            label,
          )
        ) {
          await api
            .quota()
            .then(rate)
            .catch(() => {});
        }
        domainLock.current = false;
        setDomainBusy("");
      }
    };
  const run = makeRunner(lock, mark);
  const runSkills = makeRunner(skillsLock, markSkills);
  const runSettings = makeRunner(settingsLock, markSettings);
  async function refresh() {
    const boot = await api.boot();
    set(boot);
    if (boot.quota) rate(boot.quota);
    load(true);
    void refreshSkills();
  }
  useEffect(() => {
    if (!isTauri()) {
      load(true);
      return;
    }
    void run("加载", async () => {
      const boot = await api.boot();
      const seen = boot.settings.last_seen_app_version;
      if (
        shouldShowOnboarding(
          boot.settings.onboarding_seen,
          seen,
          boot.apps.length,
        )
      ) {
        showOnboarding(true);
      } else if (shouldShowNotes(seen, version, boot.apps.length)) {
        showNotes(true);
      } else if (!seen) {
        boot.settings.last_seen_app_version = version;
        await api.settings(boot.settings);
      }
      set(boot);
      if (boot.quota) rate(boot.quota);
      load(true);
      void refreshSkills();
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
  const problems = apps.filter((r) => r.report.error || held(r));
  const checkBlocked = !apps.some((r) => canCheck(r, quota, now));
  const filesAllowed = (r: Row) => canUseFiles(r, quota, now);
  const waiting = apps.filter(needsPackage);
  const resumable = waiting.filter(filesAllowed);
  const installable = apps.filter(
    (r) => r.binding.verified && ready(r) && filesAllowed(r),
  );
  const restricted = apps.some(
    (r) =>
      !filesAllowed(r) &&
      (ready(r) || needsPackage(r) || !canCheck(r, quota, now)),
  );
  const [reviewing, setReviewing] = useState<string[]>([]);
  const interrupted =
    (paused && restricted) ||
    apps.some(held) ||
    (!paused && !!quota.retry_at && waiting.length > 0);
  const issues = totals(apps);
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
  const selectable = rows.filter((r) => !r.binding.watch);
  const {
    picked,
    targets: matchedTargets,
    unverified,
  } = selection(rows, selected, updates);
  const targets = matchedTargets.filter(
    (r) => r.binding.verified && filesAllowed(r),
  );
  const markSeen = (id: string) =>
    run("标记已读", async () => {
      await api.markSeen(id);
      await refresh();
      return "已标记为已读";
    });
  const checkSelf = () =>
    run("检查 OneUp 更新", async () => {
      const info = await api.checkSelf();
      if (!info.update_available)
        return "当前已是最新版本 v" + info.current_version;
      offer(info);
    });
  const closeOnboarding = () => {
    showOnboarding(false);
    if (
      data.settings.onboarding_seen &&
      data.settings.last_seen_app_version === version
    ) {
      return;
    }
    void run("保存", async () => {
      const settings = {
        ...data.settings,
        onboarding_seen: true,
        last_seen_app_version: data.settings.last_seen_app_version ?? version,
      };
      await api.settings(settings);
      set((old) => ({ ...old, settings }));
    });
  };
  const jumpToToken = () => {
    void run("打开 GitHub", () => api.external(PREFILLED_TOKEN_URL));
    go(2);
    setTimeout(() => {
      const section = document.getElementById("github-token");
      section?.scrollIntoView({ behavior: "smooth", block: "center" });
      const input = section?.querySelector(
        'input[type="password"]',
      ) as HTMLInputElement | null;
      input?.focus();
    }, 60);
  };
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
  const currentSkill = skills.find((s) => s.id === skillDrawer);
  const appDrawerState = useAnimatedPresence(
    current && !edit ? current : null,
  );
  const skillDrawerState = useAnimatedPresence(currentSkill ?? null);
  const disabled = !!busy;
  const skillsDisabled = !!skillsBusy;
  const settingsDisabled = !!settingsBusy;
  const setInstallerMode = (
    installer_mode: Bootstrap["settings"]["installer_mode"],
  ) => {
    const previous = data.settings;
    if (installer_mode === previous.installer_mode) return;
    void runSettings("保存设置", async () => {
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
      const errors = res.items.filter((item) => item.report.error).length;
      if (errors)
        return (
          (n > 0 ? "已添加 " + n + " 款软件，" : "") +
          errors +
          " 款候选软件暂时无法核对，请稍后重新扫描"
        );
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
          ? "已确认来源 · " + items[0].binding.name
          : "已确认 " + items.length + " 款软件的来源",
        false,
        undefined,
        items.length,
      );
    });
  const review = (rows: Row[]) =>
    run("核对安装包", async () => {
      if (!rows.length || !rows.every(filesAllowed)) return;
      const ids = rows.map((r) => r.binding.id);
      setReviewing(ids);
      try {
        const response = await api.review(ids);
        rate(response.quota);
        set((old) => ({
          ...old,
          apps: old.apps.map(
            (r) =>
              response.items.find((i) => i.binding.id === r.binding.id) ?? r,
          ),
        }));
        if (!response.quota.retry_at) return checkSummary(response.items);
      } finally {
        setReviewing([]);
      }
    });
  const check = (id?: string, force = false) =>
    run(id === undefined ? "检查更新" : "检查 " + id, async () => {
      const r = force ? await api.check(id, true) : await api.check(id);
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
      const { failed, pending, checked: fresh } = totals(r.items);
      if (id === undefined && fresh && !failed && !pending)
        checked(
          new Date().toLocaleTimeString("zh-CN", {
            hour: "2-digit",
            minute: "2-digit",
          }),
        );
      else if (id === undefined) checked("");
      if (failed || pending || r.quota.retry_at) return;
      return checkSummary(r.items);
    });
  const start = (items: Row[]) =>
    run("更新", async () => {
      const targets = items.map(
        ({ binding: b, report: r, reviewed_digest, reviewed_manifest }) => ({
          id: b.id,
          reviewed_digest,
          reviewed_manifest,
          repository: b.repository,
          tag: r.latest!,
          asset: r.matched_asset!,
        }),
      );
      choose([]);
      select("");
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
    const targets = items.filter((r) => r.binding.verified && ready(r));
    if (targets.length && targets.every(filesAllowed)) void start(targets);
  };
  const editRow = (id: string) => {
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
                {i === 1 && skillUpdatesCount > 0 && <b>{skillUpdatesCount}</b>}
              </button>
            );
          })}
        </nav>
        <footer>
          <button
            type="button"
            className="sidebar-guide ghost"
            disabled={disabled}
            onClick={() => showOnboarding(true)}
          >
            <Compass size={15} />
            <span>使用引导</span>
          </button>
          <InstallModePicker
            value={data.settings.installer_mode}
            disabled={settingsDisabled || !loaded}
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
                : page === 1
                  ? `${skills.length} 个技能 · 软链接自动去重，本地改动受保护`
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
                      批量确认来源 ({unverified.length})
                    </button>
                  )}
                </>
              ) : (
                <>
                  <button
                    disabled={disabled}
                    aria-busy={busy === "扫描本机" || undefined}
                    onClick={scan}
                  >
                    {busy === "扫描本机" ? (
                      <LoaderCircle className="animate-spin" />
                    ) : (
                      <ScanLine />
                    )}
                    {busy === "扫描本机" ? "扫描中…" : "扫描本机"}
                  </button>
                  <button
                    disabled={disabled || checkBlocked}
                    aria-busy={busy === "检查更新" || undefined}
                    title="五分钟内重复检查会使用缓存"
                    onClick={() => check()}
                  >
                    <RefreshCw
                      className={busy === "检查更新" ? "animate-spin" : ""}
                    />
                    {busy === "检查更新" ? "检查中…" : "检查更新"}
                  </button>
                </>
              )}
              <button
                className={targets.length ? "primary" : ""}
                disabled={disabled || !targets.length}
                onClick={() => update(targets)}
              >
                <ArrowUp />
                {picked.length ? "更新已选" : "全部更新"}{" "}
                {targets.length ? "(" + targets.length + ")" : ""}
              </button>
              <button
                disabled={disabled}
                onClick={() => modal({ tab: "github" })}
              >
                <Plus />
                关注 / 安装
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
            {(interrupted || problems.length > 0) && (
              <section className="check-notice" aria-label="检查结果">
                <details>
                  <summary>
                    {interrupted
                      ? paused
                        ? checkBlocked
                          ? "GitHub 暂停了检查"
                          : "部分检查暂缓，已核对的软件仍可更新"
                        : "检查尚未完成"
                      : "部分软件未能完成检查"}
                    {interrupted && " · " + waitText(wait)} · 查看详情
                  </summary>
                  <p>
                    {checkSummary(apps, false, installable.length)}
                    {issues.pending || issues.failed
                      ? "。未确认的版本会保留上次记录。"
                      : ""}
                  </p>
                  <button
                    className="small"
                    disabled={disabled || checkBlocked}
                    onClick={() => check()}
                  >
                    重新检查
                  </button>
                  {paused && quota.retry_at && (
                    <p>
                      {quota.secondary &&
                      (quota.web_retry_at ?? quota.retry_at) > now
                        ? "GitHub 要求稍后再试。"
                        : "GitHub 暂时限制了部分请求。可以正常更新的软件会显示「更新」。"}
                      预计{" "}
                      {new Date(quota.retry_at * 1000).toLocaleString("zh-CN")}{" "}
                      后可手动重试。
                    </p>
                  )}
                  {problems.map((r) => (
                    <div key={r.binding.id} className="between">
                      <button
                        className="link"
                        onClick={() => select(r.binding.id)}
                      >
                        {r.binding.name}
                      </button>
                      <span>
                        {held(r)
                          ? r.check_state === "Deferred"
                            ? "未检查"
                            : paused
                              ? "检查中断"
                              : "可重新检查"
                          : reason(r.report.error!)}{" "}
                        ·{" "}
                        {r.checked_at
                          ? "上次成功 " +
                            new Date(r.checked_at * 1000).toLocaleString(
                              "zh-CN",
                            )
                          : "暂无成功记录"}
                      </span>
                      <button
                        className="link"
                        onClick={() =>
                          run("查看发布页", () =>
                            api.external(
                              "https://github.com/" +
                                r.binding.repository +
                                "/releases",
                            ),
                          )
                        }
                      >
                        查看发布页
                      </button>
                    </div>
                  ))}
                </details>
              </section>
            )}
            {!!issues.found && (
              <div className="package-summary between">
                <span>
                  发现 {issues.found} 款新版 · {waiting.length} 款待核对安装包 ·{" "}
                  {installable.length} 款可安装
                </span>
                {!!waiting.length &&
                  (!resumable.length ? (
                    <span>安装包核对暂缓</span>
                  ) : (
                    <button
                      className="primary small"
                      disabled={disabled}
                      onClick={() => review(resumable)}
                    >
                      {reviewing.length ? "正在核对安装包" : "继续核对安装包"}
                    </button>
                  ))}
              </div>
            )}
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
                      {i === 1 ? "发现新版" : label}{" "}
                      <span>
                        {i === 1 &&
                        !issues.found &&
                        (issues.pending || issues.failed)
                          ? "尚未确认"
                          : count(i)}
                      </span>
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
                <p>
                  扫描本机已安装的软件，或通过 GitHub 链接关注新发布或安装软件。
                </p>
                <div className="actions">
                  <button
                    className="primary"
                    disabled={disabled}
                    aria-busy={busy === "扫描本机" || undefined}
                    onClick={scan}
                  >
                    {busy === "扫描本机" ? (
                      <LoaderCircle className="animate-spin" />
                    ) : (
                      <ScanLine />
                    )}
                    {busy === "扫描本机" ? "扫描中…" : "扫描本机软件"}
                  </button>
                  <button
                    disabled={disabled}
                    onClick={() => modal({ tab: "github" })}
                  >
                    <Link2 />从 GitHub 关注或安装
                  </button>
                </div>
                <small>
                  请确认新匹配的软件来源。安装包由 OneUp 自动校验 SHA-256。
                </small>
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
                    disabled={!selectable.length}
                    checked={
                      !!selectable.length && picked.length === selectable.length
                    }
                    ref={(el) => {
                      if (el)
                        el.indeterminate =
                          picked.length > 0 &&
                          picked.length < selectable.length;
                    }}
                    onChange={(e) =>
                      choose(
                        e.target.checked
                          ? selectable.map((r) => r.binding.id)
                          : [],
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
                  const suppressRowError =
                    !event &&
                    (held(r) ||
                      isMissingChecksum(t.error) ||
                      (!b.verified && /SHA-256|校验/.test(t.error ?? "")));
                  const detail =
                    (event?.reason &&
                    !/GitHub 已暂停检查|等待 GitHub 恢复后检查/.test(
                      event.reason,
                    )
                      ? event.reason
                      : null) ||
                    event?.warning ||
                    (suppressRowError ? null : t.error);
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
                        {b.watch ? (
                          <span />
                        ) : (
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
                        )}
                        <div
                          className="identity"
                          title={b.npm_package ?? b.repository}
                        >
                          <Tile name={b.name} src={images[imageKey(b)]} />
                          <span>
                            <span className="nameplate">
                              <strong>{b.name}</strong>
                              {!b.verified && (
                                <span className="fresh">新发现</span>
                              )}
                              {isAgentCli(r) && (
                                <span className="skill-source-tag">
                                  Agent CLI
                                </span>
                              )}
                              {b.source_kind === "npm" && (
                                <span className="skill-link-tag">免额度</span>
                              )}
                            </span>
                            <small>{b.npm_package ?? b.repository}</small>
                          </span>
                        </div>
                        <div>
                          {b.watch ? (
                            <>
                              <div className="versions">
                                <code>
                                  {b.watch.seen_version
                                    ? "已看 " + b.watch.seen_version
                                    : "尚未读过"}
                                </code>
                              </div>
                              <span className="fresh">仅关注</span>
                            </>
                          ) : (
                            <>
                              <div className="versions">
                                <code>
                                  {t.local?.normalized ??
                                    b.last_known_version ??
                                    "未知"}
                                  {!t.local && b.last_known_version
                                    ? "（上次）"
                                    : ""}
                                </code>
                                {!ready(r) &&
                                  t.latest &&
                                  (held(r) ||
                                    t.status === "UpdateAvailable") && (
                                    <code className="accent">
                                      {held(r) ? "上次 " : "新版 "}
                                      {t.latest}
                                    </code>
                                  )}
                                {ready(r) && (
                                  <>
                                    <ArrowRight size={13} />
                                    <code className="accent">{t.latest}</code>
                                  </>
                                )}
                              </div>
                              <small>
                                {b.source_kind === "npm"
                                  ? (b.package_manager ?? "npm") + " 全局"
                                  : modes[b.mode]}
                              </small>
                            </>
                          )}
                        </div>
                        <Status
                          paused={held(r) ? paused : !filesAllowed(r)}
                          reviewing={reviewing.includes(b.id)}
                          speed={rates[b.id]}
                          row={r}
                          event={event}
                        />
                        <div className="actions">
                          {b.watch ? (
                            b.watch.latest_version !== b.watch.seen_version ? (
                              <button
                                className="small tint"
                                disabled={disabled}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  markSeen(b.id);
                                }}
                              >
                                标记已读
                              </button>
                            ) : null
                          ) : !b.verified ? (
                            <>
                              <button
                                className="small tint"
                                disabled={disabled}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  verify([r]);
                                }}
                              >
                                确认来源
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
                          ) : needsPackage(r) && filesAllowed(r) ? (
                            <button
                              className="small tint"
                              disabled={disabled}
                              onClick={(e) => {
                                e.stopPropagation();
                                void review([r]);
                              }}
                            >
                              {t.error ? "重试核对" : "核对安装包"}
                            </button>
                          ) : t.status === "UpdateAvailable" &&
                            (!filesAllowed(r) || t.error) ? (
                            <button
                              className="small"
                              onClick={(e) => {
                                e.stopPropagation();
                                void run("查看发布页", () =>
                                  api.external(
                                    "https://github.com/" +
                                      b.repository +
                                      "/releases",
                                  ),
                                );
                              }}
                            >
                              查看发布页
                            </button>
                          ) : ready(r) ? (
                            <button
                              className="small tint"
                              disabled={disabled || !filesAllowed(r)}
                              onClick={(e) => {
                                e.stopPropagation();
                                update([r]);
                              }}
                            >
                              {failed(event) ? "重试" : "更新"}
                            </button>
                          ) : (t.error && !held(r)) || failed(event) ? (
                            <button
                              className="small"
                              disabled={disabled || !canCheck(r, quota, now)}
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
        ) : page === 1 ? (
          <SkillsPage
            skills={skills}
            busy={skillsBusy}
            disabled={skillsDisabled}
            onSelect={setSkillDrawer}
            onRefresh={refreshSkills}
            run={runSkills}
          />
        ) : (
          <SettingsPage
            checkSelf={checkSelf}
            setInstallerMode={setInstallerMode}
            showNotes={() => showNotes(true)}
            showOnboarding={() => showOnboarding(true)}
            onOpenApp={(id, kind) => {
              if (kind === "skill") {
                go(1);
                setSkillDrawer(id);
                return;
              }
              go(0);
              filter(0);
              search("");
              select(id);
            }}
            data={data}
            run={runSettings}
            rate={rate}
            quota={quota}
            refresh={refresh}
            disabled={settingsDisabled}
            onImport={() => {
              inbox([]);
              progress({});
              filter(0);
            }}
          />
        )}
      </main>
      {appDrawerState.mounted && appDrawerState.item && (
        <Details
          checking={busy === "检查 " + appDrawerState.item.binding.id}
          closing={appDrawerState.closing}
          phaseClass={appDrawerState.phaseClass}
          onTransitionEnd={appDrawerState.finishExit}
          icon={
            <Tile
              name={appDrawerState.item.binding.name}
              src={images[imageKey(appDrawerState.item.binding)]}
            />
          }
          key={appDrawerState.item.binding.id}
          row={appDrawerState.item}
          event={lastEvent(
            appDrawerState.item,
            events[appDrawerState.item.binding.id],
          )}
          onClose={() => select("")}
          onSeen={() => markSeen(appDrawerState.item!.binding.id)}
          onInstall={() => {
            const repo = appDrawerState.item!.binding.repository;
            select("");
            modal({
              tab: "github",
              initial: { repository: repo },
            });
          }}
          onEdit={() => editRow(appDrawerState.item!.binding.id)}
          onCheck={() => check(appDrawerState.item!.binding.id)}
          paused={!filesAllowed(appDrawerState.item)}
          checkBlocked={!canCheck(appDrawerState.item, quota, now)}
          onPublic={() =>
            run("设置检查方式", async () => {
              const target = appDrawerState.item!;
              await api.publicWeb(
                [target.binding.repository],
                target.web_access === "Disabled",
              );
              await refresh();
            })
          }
          onVerify={() => verify([appDrawerState.item!])}
          onIgnore={() =>
            ignore(
              appDrawerState.item!.binding.executable,
              appDrawerState.item!.binding.name,
            )
          }
          reviewing={reviewing.includes(appDrawerState.item.binding.id)}
          wait={wait}
          onForce={() => review([appDrawerState.item!])}
          onUpdate={() => update([appDrawerState.item!])}
          onRollback={async () => {
            const targetId = appDrawerState.item!.binding.id;
            progress((old) =>
              Object.fromEntries(
                Object.entries(old).filter(([id]) => id !== targetId),
              ),
            );
            await refresh();
          }}
          onSave={(b) =>
            run("保存", () => bind(b, appDrawerState.item!.binding.id))
          }
          onRemove={() =>
            run("移除", async () => {
              const target = appDrawerState.item!;
              await api.remove(target.binding.id);
              select("");
              await refresh();
              return target.binding.watch
                ? "已取消关注"
                : "已从列表移除，软件仍保留在本机";
            })
          }
          {...{ disabled, run }}
        />
      )}
      {skillDrawerState.mounted && skillDrawerState.item && (
        <SkillDrawer
          key={skillDrawerState.item.id}
          skill={skillDrawerState.item}
          busy={skillsBusy}
          disabled={skillsDisabled}
          closing={skillDrawerState.closing}
          phaseClass={skillDrawerState.phaseClass}
          onTransitionEnd={skillDrawerState.finishExit}
          onOpenDir={(id) => {
            void api.explorer("skill", id).catch((e) => {
              warn(true);
              say(String(e), true);
            });
          }}
          run={runSkills}
          onClose={() => setSkillDrawer("")}
          onUpdated={refreshSkills}
        />
      )}
      {edit && (
        <Editor
          {...edit}
          initialTab={edit.tab}
          onInstalled={async (msg, appId) => {
            await refresh();
            go(0);
            filter(0);
            search("");
            say(msg);
            if (appId) select(appId);
          }}
          onOpenApp={(id) => {
            go(0);
            filter(0);
            search("");
            select(id);
          }}
          onUpgradeApp={(id) => {
            go(0);
            filter(0);
            search("");
            select(id);
          }}
          row={apps.find((r) => r.binding.id === edit.id)}
          onClose={() => modal(undefined)}
          onSave={(b) => run("保存", () => bind(b, edit.id))}
          {...{ disabled, run }}
        />
      )}
      {onboarding && (
        <OnboardingModal
          appCount={apps.length}
          onScanNow={scan}
          onClose={closeOnboarding}
          onJumpToken={jumpToToken}
          onAuthorized={async (_login, q) => {
            rate(q);
            await refresh();
          }}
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
