import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ArrowUp,
  Check,
  ClipboardPaste,
  Download,
  ExternalLink,
  FolderOpen,
  Link2,
  LoaderCircle,
  Search,
  ShieldCheck,
} from "lucide-react";
import {
  api,
  type Binding,
  type GitHubInstallPreview,
  type InstallCandidate,
  type Mode,
  type Progress,
  type Settings,
} from "./api";
import {
  formatPublishDate,
  isChecksumVerified,
  parseGitHubLink,
} from "./githubInstall";
import { DownloadRates } from "./speed";
import { reason, size } from "./state";
import { modes, stages } from "./zh";

const INSTALL_ID = "__github_install__";

export function GitHubInstallPanel({
  initialRepo = "",
  onClose,
  onInstalled,
  onOpenApp,
  onUpgradeApp,
  onSwitchManual,
  disabled,
}: {
  initialRepo?: string;
  onClose: () => void;
  onInstalled: (message: string, appId?: string) => Promise<void>;
  onOpenApp: (appId: string) => void;
  onUpgradeApp: (appId: string) => void;
  onSwitchManual: (repo: string) => void;
  disabled: boolean;
}) {
  const [url, setUrl] = useState(initialRepo);
  const [install, setInstall] = useState(false);
  const [installerMode, setInstallerMode] =
    useState<Settings["installer_mode"]>("Interactive");
  const [silentDir, setSilentDir] = useState("");
  const [clipHint, setClipHint] = useState<{
    raw: string;
    label: string;
  } | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const [inspectError, setInspectError] = useState("");
  const [preview, setPreview] = useState<GitHubInstallPreview | null>(null);
  const [selectedName, setSelectedName] = useState("");
  const [installDir, setInstallDir] = useState("");
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [rate, setRate] = useState<string>("");
  const [installError, setInstallError] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (initialRepo) {
      void inspect(initialRepo);
      return;
    }
    inputRef.current?.focus();
    let canceled = false;
    navigator.clipboard
      ?.readText()
      .then((text) => {
        if (canceled || !text) return;
        const parsed = parseGitHubLink(text);
        if (!parsed) return;
        const label = parsed.tag
          ? `${parsed.repository} (${parsed.tag})`
          : parsed.repository;
        setClipHint({ raw: parsed.normalizedUrl, label });
      })
      .catch(() => undefined);
    return () => {
      canceled = true;
    };
  }, []);

  const selected: InstallCandidate | null =
    preview?.candidates.find((c) => c.name === selectedName) ??
    preview?.candidates[0] ??
    null;

  const inspect = async (rawOverride?: string) => {
    const target = (rawOverride ?? url).trim();
    if (!target) {
      setInspectError("请输入 GitHub 仓库或发布页链接");
      return;
    }
    setInspecting(true);
    setInspectError("");
    setInstallError("");
    setPreview(null);
    try {
      const result = await api.inspectGitHub(target);
      setPreview(result);
      setInstall(!!initialRepo && result.candidates.length > 0);
      setInstallerMode("Interactive");
      setSilentDir(result.suggested_dir ?? "");
      const first =
        result.candidates.find((c) => c.recommended) ?? result.candidates[0];
      setSelectedName(first?.name ?? "");
      setInstallDir(result.default_install_dir);
    } catch (err) {
      setInspectError(reason(String(err)));
    } finally {
      setInspecting(false);
    }
  };

  const applyClip = () => {
    if (!clipHint) return;
    setUrl(clipHint.raw);
    setClipHint(null);
    void inspect(clipHint.raw);
  };

  const installer = selected?.mode.endsWith("Installer");
  const subscribe = async () => {
    if (!preview) return;
    setInstalling(true);
    setInstallError("");
    try {
      const id = await api.subscribe(
        preview.release_url,
        preview.release_notes,
      );
      await onInstalled("已关注 " + preview.repository, id);
      onClose();
    } catch (err) {
      setInstallError(reason(String(err)));
    } finally {
      setInstalling(false);
    }
  };
  const pickInstallDir = async () => {
    const chosen = await api.pick(true);
    if (chosen) (installer ? setSilentDir : setInstallDir)(chosen);
  };

  const startInstall = async () => {
    if (!preview || !selected) return;
    if (!isChecksumVerified(selected.checksum)) return;
    setInstalling(true);
    setInstallError("");
    setRate("");
    setProgress({ id: INSTALL_ID, stage: "Queued" });

    const meter = new DownloadRates();
    let latest: Progress = { id: INSTALL_ID, stage: "Queued" };
    const timer = window.setInterval(() => {
      const next = meter.sample(performance.now())[INSTALL_ID];
      if (next) setRate(next);
    }, 500);
    let unlisten: (() => void) | undefined;

    try {
      unlisten = await listen<Omit<Progress, "id">>(
        "oneup://install-progress",
        ({ payload }) => {
          latest = { ...payload, id: INSTALL_ID };
          meter.observe(latest, performance.now());
          setProgress(latest);
        },
      );
      const result = await api.installFromGitHub({
        url: preview.release_url,
        asset_name: selected.name,
        mode: selected.mode,
        install_dir:
          selected.mode === "Portable" || selected.mode === "SingleBinaryCli"
            ? installDir.trim() || null
            : installerMode === "Silent"
              ? silentDir.trim() || null
              : null,
        installer_mode: installerMode,
        display_name: preview.repo_name,
      });
      await onInstalled(
        result.message,
        result.registered ? result.app_id : undefined,
      );
      onClose();
    } catch (err) {
      setInstallError(reason(String(err)));
    } finally {
      clearInterval(timer);
      unlisten?.();
      setInstalling(false);
      setProgress(null);
    }
  };

  const busy = disabled || inspecting || installing;
  const pct =
    progress?.stage === "Downloading" && progress.total_bytes
      ? Math.round(
          ((progress.downloaded_bytes ?? 0) * 100) / progress.total_bytes,
        )
      : null;

  return (
    <div className="gh-install">
      <div className="gh-input-row">
        <div className="gh-input-wrap">
          <Link2 size={15} className="gh-input-ico" />
          <input
            ref={inputRef}
            type="text"
            aria-label="GitHub 仓库或发布页链接"
            placeholder="粘贴 github.com/owner/repo、Release 链接或 owner/repo"
            value={url}
            disabled={busy}
            onChange={(e) => {
              setPreview(null);
              setUrl(e.target.value);
              if (inspectError) setInspectError("");
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void inspect();
              }
            }}
          />
        </div>
        <button
          type="button"
          className="primary"
          disabled={busy || !url.trim()}
          aria-busy={inspecting || undefined}
          onClick={() => void inspect()}
        >
          {inspecting ? (
            <LoaderCircle className="animate-spin" size={15} />
          ) : (
            <Search size={15} />
          )}
          {inspecting ? "识别中…" : "识别项目"}
        </button>
      </div>

      {clipHint && !preview && (
        <button
          type="button"
          className="gh-clip-chip"
          disabled={busy}
          onClick={applyClip}
        >
          <ClipboardPaste size={13} />
          <span>检测到剪贴板链接：{clipHint.label} · 点此填入</span>
        </button>
      )}

      {inspectError && (
        <div className="gh-alert danger" role="alert">
          <AlertTriangle size={15} />
          <span>{inspectError}</span>
        </div>
      )}

      {!preview && !inspecting && !inspectError && (
        <div className="gh-empty-hint">
          <p>
            支持粘贴任意 GitHub 仓库、Releases
            或指定标签页链接，自动匹配适合本机的 Windows
            安装包。也可以仅关注发布动态，无需下载或安装。
          </p>
          <button
            type="button"
            className="link"
            disabled={busy}
            onClick={() => onSwitchManual(url.trim())}
          >
            已经装在电脑上了？切换到手动绑定本地程序 →
          </button>
        </div>
      )}

      {preview && (
        <div className="gh-result">
          <div className="gh-meta-card">
            <div className="between">
              <div className="gh-meta-title">
                <strong>{preview.repository}</strong>
                <code className="gh-tag">{preview.tag_name || "尚未发布"}</code>
                {preview.published_at && (
                  <small>{formatPublishDate(preview.published_at)}</small>
                )}
              </div>
              <button
                type="button"
                className="link"
                onClick={() => void api.external(preview.release_url)}
              >
                发布页
                <ExternalLink size={12} />
              </button>
            </div>
            {preview.used_web_fallback && (
              <small className="block mt-1">
                当前 API 额度已用完，版本信息来自 GitHub 公开发布页。
              </small>
            )}
            {preview.release_notes && (
              <p className="gh-notes-snippet">
                {preview.release_notes.slice(0, 600)}
                {preview.release_notes.length > 600 ? "…" : ""}
              </p>
            )}
          </div>

          <div className="add-mode-tabs" role="group" aria-label="项目操作">
            <button
              className={"add-mode-tab" + (!install ? " active" : "")}
              disabled={busy}
              aria-pressed={!install}
              onClick={() => {
                setInstall(false);
                setInstallError("");
              }}
            >
              仅关注更新
            </button>
            <button
              className={"add-mode-tab" + (install ? " active" : "")}
              disabled={busy || !preview.candidates.length}
              aria-pressed={install}
              onClick={() => {
                setInstall(true);
                setInstallError("");
              }}
            >
              安装到本机
            </button>
          </div>
          {!install && (
            <p>
              只提醒新发布，不会下载或安装软件。
              {!preview.candidates.length &&
                "此版本暂无兼容的 Windows 安装包。"}
            </p>
          )}
          {preview.local_state.status !== "NotInstalled" && (
            <div
              className={
                "gh-local-card " +
                (preview.local_state.status === "UpdateAvailable"
                  ? "upgrade"
                  : "ok")
              }
            >
              <div>
                {preview.local_state.status === "UpToDate" && (
                  <>
                    <strong>
                      <Check size={14} strokeWidth={2.5} />
                      本机已是最新版 {preview.local_state.local_version}
                    </strong>
                    <small>
                      {preview.local_state.name} 已在 OneUp 追踪列表中。
                    </small>
                  </>
                )}
                {preview.local_state.status === "Ahead" && (
                  <>
                    <strong>
                      <Check size={14} strokeWidth={2.5} />
                      本机版本较新（{
                        preview.local_state.local_version
                      } &gt; {preview.local_state.latest_version}）
                    </strong>
                    <small>
                      {preview.local_state.name} 已在 OneUp 追踪列表中。
                    </small>
                  </>
                )}
                {preview.local_state.status === "UpdateAvailable" && (
                  <>
                    <strong>
                      <ArrowUp size={14} />
                      本机当前 v{preview.local_state.local_version} → 可升级到 v
                      {preview.local_state.latest_version}
                    </strong>
                    <small>
                      {preview.local_state.name} 已追踪，可直接打开详情或升级。
                    </small>
                  </>
                )}
                {preview.local_state.status === "InstalledUnknownVersion" && (
                  <>
                    <strong>本机已追踪 {preview.local_state.name}</strong>
                    <small>暂未识别到版本号，可在详情中检查更新。</small>
                  </>
                )}
              </div>
              <div className="actions">
                {preview.local_state.status === "UpdateAvailable" ? (
                  <button
                    type="button"
                    className="primary small"
                    disabled={installing}
                    onClick={() => {
                      onClose();
                      onUpgradeApp(
                        preview.local_state.status === "UpdateAvailable"
                          ? preview.local_state.app_id
                          : "",
                      );
                    }}
                  >
                    前往升级
                  </button>
                ) : (
                  <button
                    type="button"
                    className="small tint"
                    disabled={installing}
                    onClick={() => {
                      const appId =
                        preview.local_state.status !== "NotInstalled"
                          ? preview.local_state.app_id
                          : "";
                      onClose();
                      if (appId) onOpenApp(appId);
                    }}
                  >
                    查看详情
                  </button>
                )}
              </div>
            </div>
          )}

          {install && preview.local_state.status === "NotInstalled" && (
            <>
              <div className="gh-candidates">
                <div className="gh-section-label">选择 Windows 安装包</div>
                {preview.candidates.map((c) => {
                  const verified = isChecksumVerified(c.checksum);
                  const active = selected?.name === c.name;
                  return (
                    <label
                      key={c.name}
                      className={"gh-candidate" + (active ? " active" : "")}
                    >
                      <input
                        type="radio"
                        name="gh_candidate"
                        checked={active}
                        disabled={installing}
                        onChange={() => setSelectedName(c.name)}
                      />
                      <div className="min-w-0 flex-1">
                        <div className="gh-cand-head">
                          <span className="gh-cand-badge">{c.label}</span>
                          <span
                            className={
                              "gh-sum-badge " + (verified ? "ok" : "warn")
                            }
                          >
                            {verified ? (
                              <ShieldCheck size={12} />
                            ) : (
                              <AlertTriangle size={12} />
                            )}
                            {c.checksum === "OfficialDigest"
                              ? "官方 SHA-256 校验就绪"
                              : c.checksum === "ManifestMatched"
                                ? "校验清单已匹配"
                                : "未提供校验信息"}
                          </span>
                        </div>
                        <code className="gh-cand-name">{c.name}</code>
                      </div>
                    </label>
                  );
                })}
              </div>

              {selected && !isChecksumVerified(selected.checksum) && (
                <div className="gh-alert amber" role="status">
                  <AlertTriangle size={15} />
                  <span>
                    {selected.checksum_note}{" "}
                    <button
                      type="button"
                      className="link"
                      onClick={() => void api.external(preview.release_url)}
                    >
                      前往发布页下载 ↗
                    </button>
                  </span>
                </div>
              )}

              {selected &&
                isChecksumVerified(selected.checksum) &&
                (selected.mode === "UserInstaller" ||
                  selected.mode === "SystemInstaller") && (
                  <div className="gh-mode-row">
                    <span className="gh-section-label mb-0">安装方式</span>
                    <div className="actions">
                      {(["Silent", "Interactive"] as const).map((m) => (
                        <button
                          key={m}
                          type="button"
                          className={
                            "small " + (installerMode === m ? "tint" : "")
                          }
                          disabled={installing}
                          onClick={() => setInstallerMode(m)}
                        >
                          {m === "Silent" ? "静默安装" : "弹出向导"}
                        </button>
                      ))}
                    </div>
                  </div>
                )}

              {selected &&
                isChecksumVerified(selected.checksum) &&
                (!installer || installerMode === "Silent") && (
                  <div className="gh-dir-box">
                    <div className="gh-section-label">安装位置</div>
                    <div className="gh-dir-row">
                      <input
                        type="text"
                        value={installer ? silentDir : installDir}
                        disabled={installing}
                        onChange={(e) =>
                          (installer ? setSilentDir : setInstallDir)(
                            e.target.value,
                          )
                        }
                        aria-label="安装位置"
                      />
                      <button
                        type="button"
                        disabled={installing}
                        onClick={() => void pickInstallDir()}
                      >
                        <FolderOpen size={14} />
                        选择文件夹
                      </button>
                    </div>
                    <small>
                      {installer ? (
                        "留空使用安装包默认位置。若无法确认支持指定目录，将停止安装，请切换为「弹出向导」。"
                      ) : (
                        <>校验通过后将自动注册为「{modes[selected.mode]}」。</>
                      )}
                    </small>
                  </div>
                )}
            </>
          )}
          {installing && progress && (
            <div className="gh-progress" role="status">
              <div className="between">
                <span>
                  {stages[progress.stage] ?? "正在安装"}
                  {pct != null && ` · ${pct}%`}
                </span>
                {progress.stage === "Downloading" && (
                  <small className="tabular-nums">
                    {size(progress.downloaded_bytes ?? 0)}
                    {progress.total_bytes
                      ? ` / ${size(progress.total_bytes)}`
                      : ""}
                    {rate ? ` · ${rate}` : ""}
                  </small>
                )}
              </div>
              <div
                role="progressbar"
                aria-valuenow={pct ?? undefined}
                className="mt-1.5 h-1.5 rounded-full overflow-hidden bg-slate-200/80 dark:bg-slate-700/70"
              >
                <div
                  className={
                    "h-full rounded-full bg-gradient-to-r from-blue-500 to-indigo-500 transition-all duration-300" +
                    (pct == null ? " shimmer" : "")
                  }
                  style={pct == null ? undefined : { width: pct + "%" }}
                />
              </div>
            </div>
          )}

          {installError && (
            <div className="gh-alert danger" role="alert">
              <AlertTriangle size={15} />
              <span>{installError}</span>
            </div>
          )}

          <div className="actions justify-end mt-4">
            <button type="button" disabled={installing} onClick={onClose}>
              取消
            </button>
            {!install ? (
              <button
                type="button"
                className="primary"
                disabled={busy || preview.watching}
                onClick={() => void subscribe()}
              >
                {preview.watching ? "已关注" : "加入关注"}
              </button>
            ) : preview.local_state.status !==
              "NotInstalled" ? null : selected &&
              isChecksumVerified(selected.checksum) ? (
              <button
                type="button"
                className="primary"
                disabled={busy}
                aria-busy={installing || undefined}
                onClick={() => void startInstall()}
              >
                {installing ? (
                  <LoaderCircle className="animate-spin" size={15} />
                ) : (
                  <Download size={15} />
                )}
                {installing ? "正在校验安装…" : "校验并安装"}
              </button>
            ) : (
              <button
                type="button"
                className="tint"
                onClick={() => void api.external(preview.release_url)}
              >
                前往发布页
                <ExternalLink size={14} />
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export type AddModalMode = "github" | "npm" | "manual";

export function pickInitialAddMode(initial?: Partial<Binding>): AddModalMode {
  return initial?.path ? "manual" : "github";
}

export type { Mode };
