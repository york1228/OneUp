import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ArrowUp,
  Check,
  ChevronRight,
  FolderOpen,
  GitBranch,
  Link2,
  LoaderCircle,
  RefreshCw,
  RotateCcw,
  ScanLine,
  Search,
  ShieldAlert,
  Sparkles,
  X,
} from "lucide-react";
import {
  api,
  type Run,
  type SkillStatus,
  type SkillView,
} from "./api";
import { Overlay } from "./overlays";
import { formatLocalPath, size } from "./state";

export const SKILL_STATUS_LABELS: Record<SkillStatus, string> = {
  Local: "本地技能",
  UpToDate: "已最新",
  UpdateAvailable: "有更新",
  LocalModified: "本地有修改",
  Skipped: "已跳过",
  Error: "检查失败",
};

export function skillSourceLabel(source: SkillView["source"]): string {
  switch (source.kind) {
    case "git":
      return "Git 仓库";
    case "lockfile":
      return "清单来源";
    case "manual_github":
      return "已关联 GitHub";
    default:
      return "纯本地";
  }
}

export function skillSourceDetail(source: SkillView["source"]): string {
  switch (source.kind) {
    case "git":
      return source.github_repo
        ? `${source.github_repo} (${source.branch})`
        : `${source.remote_url || "本地 Git"} (${source.branch})`;
    case "lockfile":
    case "manual_github":
      return source.subpath
        ? `${source.github_repo}/${source.subpath}`
        : source.github_repo;
    default:
      return "尚未关联远端来源";
  }
}

export function filterSkills(
  skills: SkillView[],
  statusFilter: string,
  toolFilter: string,
  query: string,
): SkillView[] {
  const q = query.trim().toLowerCase();
  return skills.filter((s) => {
    if (statusFilter === "update" && s.status !== "UpdateAvailable") return false;
    if (statusFilter === "modified" && s.status !== "LocalModified") return false;
    if (statusFilter === "local" && s.source.kind !== "local") return false;
    if (
      toolFilter !== "all" &&
      !s.entries.some((e) => e.tool_label === toolFilter)
    ) {
      return false;
    }
    if (q) {
      const hay = [
        s.name,
        s.description,
        s.canonical_path,
        skillSourceDetail(s.source),
        ...s.entries.map((e) => e.tool_label),
      ]
        .join(" ")
        .toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });
}

export function safeUpdatableSkills(skills: SkillView[]): SkillView[] {
  return skills.filter(
    (s) => s.status === "UpdateAvailable" && s.local_modified.length === 0,
  );
}

export function SkillDiffViewer({
  diff,
  truncated,
}: {
  diff: string;
  truncated: boolean;
}) {
  const lines = diff.split("\n");
  return (
    <div className="skill-diff">
      <div className="skill-diff-head">
        <span>变更预览</span>
        {truncated && <small>内容较长，已安全截断</small>}
      </div>
      <div className="skill-diff-body">
        {lines.map((line, idx) => {
          const cls =
            line.startsWith("+") && !line.startsWith("+++")
              ? "add"
              : line.startsWith("-") && !line.startsWith("---")
                ? "del"
                : line.startsWith("@@") || line.startsWith("Binary files")
                  ? "meta"
                  : "";
          return (
            <div key={idx} className={"skill-diff-line " + cls}>
              {line || " "}
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function SkillDrawer({
  skill,
  busy = "",
  disabled,
  closing = false,
  phaseClass = "is-open",
  onTransitionEnd,
  onOpenDir,
  run,
  onClose,
  onUpdated,
}: {
  skill: SkillView;
  busy?: string;
  disabled: boolean;
  closing?: boolean;
  phaseClass?: string;
  onTransitionEnd?: () => void;
  onOpenDir?: (id: string) => void;
  run: Run;
  onClose: () => void;
  onUpdated: () => Promise<void>;
}) {
  const [githubUrl, setGithubUrl] = useState("");
  const isModified =
    skill.status === "LocalModified" || skill.local_modified.length > 0;
  const canRollback =
    !!skill.rollback && skill.rollback.expires_at * 1000 > Date.now();
  const canUpdate =
    skill.source.kind !== "local" &&
    (skill.status === "UpdateAvailable" || isModified);

  const handleBind = (e: React.FormEvent) => {
    e.preventDefault();
    if (!githubUrl.trim()) return;
    void run("关联 GitHub 来源", async () => {
      await api.bindSkillGithub(skill.id, githubUrl.trim());
      setGithubUrl("");
      await onUpdated();
      return "已关联 GitHub 来源，现在可以检查更新";
    });
  };

  return (
    <Overlay
      drawer
      closing={closing}
      phaseClass={phaseClass}
      onTransitionEnd={onTransitionEnd}
      icon={
        <span className={"tile color" + (skill.name.charCodeAt(0) % 5)}>
          {skill.name.slice(0, 1).toUpperCase()}
        </span>
      }
      title={skill.name}
      onClose={onClose}
    >
      <div className="drawerbody">
        <div className="flex gap-2 items-center flex-wrap">
          <span className="skill-source-tag">
            {skillSourceLabel(skill.source)}
          </span>
          {skill.shared_symlink && (
            <span className="skill-link-tag">软链接共享</span>
          )}
          <span
            className={
              "status " +
              (skill.status === "UpToDate"
                ? "g2"
                : skill.status === "UpdateAvailable"
                  ? "g1"
                  : skill.status === "LocalModified"
                    ? "g4"
                    : skill.status === "Error"
                      ? "g3"
                      : "")
            }
          >
            {skill.status === "UpToDate" ? (
              <Check size={12} strokeWidth={2.5} />
            ) : (
              <i />
            )}
            {SKILL_STATUS_LABELS[skill.status]}
          </span>
        </div>

        {skill.description && <p className="skill-desc">{skill.description}</p>}

        {isModified && (
          <div className="skill-warn-box" role="alert">
            <div className="skill-warn-title">
              <ShieldAlert size={16} />
              <strong>检测到本地修改，已暂停自动覆盖</strong>
            </div>
            <p>
              为避免丢失你的调整，此技能不会参与「全部安全更新」。以下文件存在本地改动：
            </p>
            {skill.local_modified.length > 0 && (
              <ul className="skill-file-list">
                {skill.local_modified.map((f) => (
                  <li key={f}>
                    <code>{f}</code>
                  </li>
                ))}
              </ul>
            )}
            <div className="actions flex-wrap mt-3">
              <button
                className="primary small"
                disabled={disabled}
                aria-busy={busy === "备份并覆盖更新" || undefined}
                onClick={() =>
                  run("备份并覆盖更新", async () => {
                    const res = await api.updateSkill(skill.id, true);
                    await onUpdated();
                    return res.message;
                  })
                }
              >
                {busy === "备份并覆盖更新" ? (
                  <LoaderCircle className="animate-spin" size={14} />
                ) : (
                  <ArrowUp size={14} />
                )}
                {busy === "备份并覆盖更新" ? "更新中…" : "先留备份，再覆盖更新"}
              </button>
              <button
                className="small"
                disabled={disabled || !skill.remote_ref}
                aria-busy={busy === "跳过此次更新" || undefined}
                onClick={() =>
                  run("跳过此次更新", async () => {
                    await api.skipSkillUpdate(
                      skill.id,
                      skill.remote_ref ?? "skipped",
                    );
                    await onUpdated();
                    return "已保留本地修改并跳过此次更新";
                  })
                }
              >
                保留本地，跳过此次
              </button>
            </div>
          </div>
        )}

        <div className="actions my-4 flex-wrap">
          {skill.source.kind !== "local" && (
            <button
              disabled={disabled}
              aria-busy={busy === "检查技能更新" || undefined}
              onClick={() =>
                run("检查技能更新", async () => {
                  await api.checkSkill(skill.id);
                  await onUpdated();
                  return "已完成检查";
                })
              }
            >
              <RefreshCw
                size={14}
                className={busy === "检查技能更新" ? "animate-spin" : ""}
              />
              {busy === "检查技能更新" ? "检查中…" : "检查更新"}
            </button>
          )}
          {canUpdate && !isModified && (
            <button
              className="primary"
              disabled={disabled}
              aria-busy={busy === "更新技能" || undefined}
              onClick={() =>
                run("更新技能", async () => {
                  const res = await api.updateSkill(skill.id, false);
                  await onUpdated();
                  return res.message;
                })
              }
            >
              {busy === "更新技能" ? (
                <LoaderCircle className="animate-spin" size={14} />
              ) : (
                <ArrowUp size={14} />
              )}
              {busy === "更新技能" ? "更新中…" : "安全更新"}
            </button>
          )}
          {canRollback && skill.rollback && (
            <button
              disabled={disabled}
              aria-busy={busy === "回退技能" || undefined}
              onClick={() =>
                run("回退技能", async () => {
                  await api.rollbackSkill(skill.id, skill.rollback!.generation);
                  await onUpdated();
                  return "已回退到更新前版本";
                })
              }
            >
              {busy === "回退技能" ? (
                <LoaderCircle className="animate-spin" size={14} />
              ) : (
                <RotateCcw size={14} />
              )}
              {busy === "回退技能" ? "回退中…" : "回退到更新前版本"}
            </button>
          )}
          <button
            type="button"
            onClick={() => {
              if (onOpenDir) {
                onOpenDir(skill.id);
              } else {
                void run("打开技能目录", () => api.explorer("skill", skill.id));
              }
            }}
          >
            <FolderOpen size={14} />
            打开技能目录
          </button>
        </div>

        {skill.error && (
          <p className="danger flex items-center gap-1.5">
            <AlertTriangle size={14} />
            {skill.error}
          </p>
        )}

        {skill.summary && (
          <div className="panel skill-meta-box">
            <strong>更新摘要</strong>
            <p className="mt-1">{skill.summary}</p>
            {skill.changed_files.length > 0 && (
              <div className="mt-2">
                <small>受影响文件（{skill.changed_files.length}）</small>
                <ul className="skill-file-list">
                  {skill.changed_files.slice(0, 30).map((f) => (
                    <li key={f}>
                      <code>{f}</code>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        )}

        {skill.diff_preview && (
          <SkillDiffViewer
            diff={skill.diff_preview}
            truncated={skill.diff_truncated}
          />
        )}

        {skill.source.kind === "local" && (
          <form className="panel skill-bind-box" onSubmit={handleBind}>
            <strong>
              <Link2 size={14} />
              关联 GitHub 来源
            </strong>
            <p className="mt-1">
              粘贴仓库或子目录链接（如 owner/repo 或
              https://github.com/owner/repo/tree/main/skills/demo），即可开启更新提醒。
            </p>
            <div className="actions mt-3">
              <input
                type="text"
                aria-label="关联 GitHub 链接"
                placeholder="owner/repo 或 GitHub /tree/ 链接"
                value={githubUrl}
                disabled={disabled}
                onChange={(e) => setGithubUrl(e.target.value)}
              />
              <button
                className="primary small"
                disabled={disabled || !githubUrl.trim()}
                aria-busy={busy === "关联 GitHub 来源" || undefined}
              >
                {busy === "关联 GitHub 来源" ? "保存中…" : "保存来源"}
              </button>
            </div>
          </form>
        )}

        <dl className="panel info">
          <dt>更新来源</dt>
          <dd>
            <code>{skillSourceDetail(skill.source)}</code>
          </dd>
          <dt>真实目录</dt>
          <dd>{formatLocalPath(skill.canonical_path)}</dd>
          <dt>所属工具</dt>
          <dd>
            <div className="skill-entry-list">
              {skill.entries.map((e) => (
                <div key={e.link_path} className="skill-entry-item">
                  <span className="skill-tool-chip">{e.tool_label}</span>
                  {e.is_symlink && <small>（软链接）</small>}
                  <code>{formatLocalPath(e.link_path)}</code>
                </div>
              ))}
            </div>
          </dd>
          <dt>上次检查</dt>
          <dd>
            {skill.checked_at
              ? new Date(skill.checked_at * 1000).toLocaleString("zh-CN")
              : "尚未检查"}
          </dd>
          {canRollback && skill.rollback && (
            <>
              <dt>回退快照</dt>
              <dd>
                已保留 {size(skill.rollback.size_bytes)}（14 天内可一键恢复）
              </dd>
            </>
          )}
        </dl>
      </div>
    </Overlay>
  );
}

export function SkillsPage({
  skills,
  busy,
  disabled,
  onSelect,
  onRefresh,
  run,
}: {
  skills: SkillView[];
  busy: string;
  disabled: boolean;
  onSelect: (id: string) => void;
  onRefresh: () => Promise<void>;
  run: Run;
}) {
  const [statusFilter, setStatusFilter] = useState("all");
  const [toolFilter, setToolFilter] = useState("all");
  const [query, setQuery] = useState("");

  useEffect(() => {
    void onRefresh();
  }, []);

  const toolLabels = useMemo(() => {
    const set = new Set<string>();
    for (const s of skills) {
      for (const e of s.entries) set.add(e.tool_label);
    }
    return [...set].sort();
  }, [skills]);

  const safeTargets = useMemo(() => safeUpdatableSkills(skills), [skills]);
  const visible = useMemo(
    () => filterSkills(skills, statusFilter, toolFilter, query),
    [skills, statusFilter, toolFilter, query],
  );

  const count = (key: string) => {
    if (key === "all") return skills.length;
    if (key === "update")
      return skills.filter((s) => s.status === "UpdateAvailable").length;
    if (key === "modified")
      return skills.filter((s) => s.status === "LocalModified").length;
    if (key === "local")
      return skills.filter((s) => s.source.kind === "local").length;
    return 0;
  };

  return (
    <>
      <div className="actions skill-toolbar">
        <button
          disabled={disabled}
          aria-busy={busy === "扫描技能目录" || undefined}
          onClick={() =>
            run("扫描技能目录", async () => {
              const res = await api.scanSkills();
              await onRefresh();
              return `扫描完成，共发现 ${res.skills.length} 个技能`;
            })
          }
        >
          {busy === "扫描技能目录" ? (
            <LoaderCircle className="animate-spin" size={15} />
          ) : (
            <ScanLine size={15} />
          )}
          {busy === "扫描技能目录" ? "扫描中…" : "扫描技能目录"}
        </button>
        <button
          disabled={disabled || !skills.some((s) => s.source.kind !== "local")}
          aria-busy={busy === "检查技能更新" || undefined}
          onClick={() =>
            run("检查技能更新", async () => {
              await api.checkSkills();
              await onRefresh();
              return "技能更新检查完成";
            })
          }
        >
          <RefreshCw
            size={15}
            className={busy === "检查技能更新" ? "animate-spin" : ""}
          />
          {busy === "检查技能更新" ? "检查中…" : "检查更新"}
        </button>
        <button
          className={safeTargets.length ? "primary" : ""}
          disabled={disabled || !safeTargets.length}
          aria-busy={busy === "全部安全更新" || undefined}
          onClick={() =>
            run("全部安全更新", async () => {
              const results = await api.updateAllSafeSkills();
              await onRefresh();
              const ok = results.filter((r) => r.updated).length;
              return ok
                ? `已安全更新 ${ok} 个技能（有本地修改的已自动跳过）`
                : "没有可安全更新的技能";
            })
          }
        >
          {busy === "全部安全更新" ? (
            <LoaderCircle className="animate-spin" size={15} />
          ) : (
            <ArrowUp size={15} />
          )}
          {busy === "全部安全更新"
            ? "更新中…"
            : `全部安全更新${safeTargets.length ? ` (${safeTargets.length})` : ""}`}
        </button>
      </div>

      <div className="tools">
        <div className="tabs">
          {[
            ["all", "全部"],
            ["update", "有更新"],
            ["modified", "本地有修改"],
            ["local", "纯本地"],
          ].map(([key, label]) => (
            <button
              key={key}
              aria-pressed={statusFilter === key}
              onClick={() => setStatusFilter(key)}
            >
              {label} <span>{count(key)}</span>
            </button>
          ))}
        </div>
        <label className="search">
          <Search />
          <input
            aria-label="搜索技能名称或目录"
            placeholder="搜索技能名称或来源"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          {query && (
            <button aria-label="清空搜索" onClick={() => setQuery("")}>
              <X />
            </button>
          )}
        </label>
      </div>

      {toolLabels.length > 0 && (
        <div className="skill-chips" role="group" aria-label="按所属目录筛选">
          <button
            type="button"
            className={"skill-chip" + (toolFilter === "all" ? " active" : "")}
            onClick={() => setToolFilter("all")}
          >
            全部目录
          </button>
          {toolLabels.map((label) => (
            <button
              key={label}
              type="button"
              className={
                "skill-chip" + (toolFilter === label ? " active" : "")
              }
              onClick={() => setToolFilter(label)}
            >
              {label}
            </button>
          ))}
        </div>
      )}

      {!skills.length ? (
        <div className="welcome">
          <Sparkles size={40} className="opacity-60 mb-2" />
          <h2>管理你的 AI Skills</h2>
          <p>
            自动扫描常见工具目录里的 SKILL.md，合并软链接共享项，并在更新前检查本地修改、预览变更、保留 14 天回退快照。
          </p>
          <div className="actions">
            <button
              className="primary"
              disabled={disabled}
              aria-busy={busy === "扫描技能目录" || undefined}
              onClick={() =>
                run("扫描技能目录", async () => {
                  const res = await api.scanSkills();
                  await onRefresh();
                  return `扫描完成，共发现 ${res.skills.length} 个技能`;
                })
              }
            >
              {busy === "扫描技能目录" ? (
                <LoaderCircle className="animate-spin" size={16} />
              ) : (
                <ScanLine size={16} />
              )}
              {busy === "扫描技能目录" ? "扫描中…" : "扫描技能目录"}
            </button>
          </div>
          <small>默认不会改动你的任何本地文件，可在设置页配置扫描目录。</small>
        </div>
      ) : !visible.length ? (
        <p className="py-6 text-center">没有符合条件的技能</p>
      ) : (
        <div className="panel list">
          <div className="skills-gridrow legend">
            <span>技能 / 摘要</span>
            <span>所属目录</span>
            <span>更新来源</span>
            <span>状态</span>
            <span>操作</span>
          </div>
          {visible.map((s) => (
            <article
              key={s.id}
              className="item"
              onClick={(e) => {
                if (!(e.target as Element).closest("button")) onSelect(s.id);
              }}
            >
              <div className="skills-gridrow">
                <div className="identity" title={formatLocalPath(s.canonical_path)}>
                  <span
                    className={"tile color" + (s.name.charCodeAt(0) % 5)}
                  >
                    {s.name.slice(0, 1).toUpperCase()}
                  </span>
                  <span className="min-w-0">
                    <span className="nameplate">
                      <strong>{s.name}</strong>
                      {s.shared_symlink && (
                        <span className="skill-link-tag">软链接共享</span>
                      )}
                    </span>
                    <small>{s.description || formatLocalPath(s.canonical_path)}</small>
                  </span>
                </div>
                <div className="skill-entry-chips">
                  {[...new Set(s.entries.map((e) => e.tool_label))].map(
                    (label) => (
                      <span key={label} className="skill-tool-chip">
                        {label}
                      </span>
                    ),
                  )}
                </div>
                <div className="min-w-0">
                  <div className="skill-src-line">
                    {s.source.kind === "git" ? (
                      <GitBranch size={12} />
                    ) : s.source.kind === "local" ? (
                      <FolderOpen size={12} />
                    ) : (
                      <Link2 size={12} />
                    )}
                    <span>{skillSourceLabel(s.source)}</span>
                  </div>
                  <small className="truncate block">
                    {skillSourceDetail(s.source)}
                  </small>
                </div>
                <span
                  className={
                    "status " +
                    (s.status === "UpToDate"
                      ? "g2"
                      : s.status === "UpdateAvailable"
                        ? "g1"
                        : s.status === "LocalModified"
                          ? "g4"
                          : s.status === "Error"
                            ? "g3"
                            : "")
                  }
                >
                  {s.status === "UpToDate" ? (
                    <Check size={12} strokeWidth={2.5} />
                  ) : (
                    <i />
                  )}
                  {SKILL_STATUS_LABELS[s.status]}
                </span>
                <div className="actions">
                  {s.status === "UpdateAvailable" &&
                    s.local_modified.length === 0 && (
                      <button
                        className="small tint"
                        disabled={disabled}
                        onClick={(e) => {
                          e.stopPropagation();
                          void run("更新技能", async () => {
                            const res = await api.updateSkill(s.id, false);
                            await onRefresh();
                            return res.message;
                          });
                        }}
                      >
                        更新
                      </button>
                    )}
                  {s.status === "LocalModified" && (
                    <button
                      className="small"
                      disabled={disabled}
                      onClick={(e) => {
                        e.stopPropagation();
                        onSelect(s.id);
                      }}
                    >
                      查看改动
                    </button>
                  )}
                  <button
                    className="icon ghost"
                    aria-label={"查看 " + s.name + " 详情"}
                    onClick={(e) => {
                      e.stopPropagation();
                      onSelect(s.id);
                    }}
                  >
                    <ChevronRight />
                  </button>
                </div>
              </div>
            </article>
          ))}
        </div>
      )}
    </>
  );
}
