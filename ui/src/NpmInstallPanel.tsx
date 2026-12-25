import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  Download,
  LoaderCircle,
  Package,
  Search,
} from "lucide-react";
import {
  api,
  type NpmInspectPreview,
  type NpmLogEvent,
} from "./api";
import { reason } from "./state";

export function NpmInstallPanel({
  onClose,
  onInstalled,
  onOpenApp,
  disabled,
}: {
  onClose: () => void;
  onInstalled: (message: string, appId?: string) => Promise<void>;
  onOpenApp: (appId: string) => void;
  disabled: boolean;
}) {
  const [input, setInput] = useState("");
  const [inspecting, setInspecting] = useState(false);
  const [inspectError, setInspectError] = useState("");
  const [preview, setPreview] = useState<NpmInspectPreview | null>(null);
  const [watchOnly, setWatchOnly] = useState(false);
  const [manager, setManager] = useState("npm");
  const [installing, setInstalling] = useState(false);
  const [logs, setLogs] = useState<string[]>([]);
  const [installError, setInstallError] = useState("");

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void listen<NpmLogEvent>("oneup://npm-log", ({ payload }) => {
      if (payload.id === "__add__") {
        setLogs((old) => [...old.slice(-80), payload.line]);
      }
    }).then((stop) => {
      unlisten = stop;
    });
    return () => {
      unlisten?.();
    };
  }, []);

  const inspect = async () => {
    const target = input.trim();
    if (!target) {
      setInspectError("请输入 npm 包名或 npmjs.com 链接");
      return;
    }
    setInspecting(true);
    setInspectError("");
    setInstallError("");
    setPreview(null);
    try {
      const res = await api.inspectNpm(target);
      setPreview(res);
      if (res.available_managers.length > 0) {
        setManager(res.available_managers[0]);
      }
    } catch (e) {
      setInspectError(reason(String(e)));
    } finally {
      setInspecting(false);
    }
  };

  const submit = async () => {
    if (!preview) return;
    setInstalling(true);
    setInstallError("");
    setLogs([]);
    try {
      const id = await api.addNpm(preview.package, manager, watchOnly);
      await onInstalled(
        watchOnly
          ? `已关注 ${preview.display_name} (${preview.package})`
          : `已安装并追踪 ${preview.display_name} v${preview.version}`,
        id,
      );
      onClose();
    } catch (e) {
      setInstallError(reason(String(e)));
    } finally {
      setInstalling(false);
    }
  };

  const busy = disabled || inspecting || installing;

  return (
    <div className="gh-install">
      <div className="gh-input-row">
        <div className="gh-input-wrap">
          <Package size={15} className="gh-input-ico" />
          <input
            type="text"
            aria-label="npm 包名或链接"
            placeholder="输入 @openai/codex 或 npmjs.com/package/...（免额度）"
            value={input}
            disabled={busy}
            onChange={(e) => {
              setPreview(null);
              setInput(e.target.value);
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
          disabled={busy || !input.trim()}
          onClick={() => void inspect()}
        >
          {inspecting ? (
            <LoaderCircle className="animate-spin" size={15} />
          ) : (
            <Search size={15} />
          )}
          {inspecting ? "查询中…" : "查询版本"}
        </button>
      </div>

      {inspectError && (
        <div className="gh-alert danger" role="alert">
          <AlertTriangle size={15} />
          <span>{inspectError}</span>
        </div>
      )}

      {!preview && !inspecting && !inspectError && (
        <div className="gh-empty-hint">
          <p>
            直连 npm 公开源核对最新版本，<strong>不消耗 GitHub API 额度</strong>。
            常用示例：<code>@anthropic-ai/claude-code</code>、
            <code>@openai/codex</code>、<code>@google/gemini-cli</code>、
            <code>opencode-ai</code>。
          </p>
        </div>
      )}

      {preview && (
        <div className="gh-result">
          <div className="gh-meta-card">
            <div className="between">
              <div className="gh-meta-title">
                <strong>{preview.display_name}</strong>
                <code className="gh-tag">v{preview.version}</code>
                <span className="skill-source-tag">免额度</span>
              </div>
              <small>{preview.package}</small>
            </div>
            {preview.description && (
              <p className="gh-notes-snippet">{preview.description}</p>
            )}
          </div>

          {preview.already_tracked_id ? (
            <div className="gh-local-card ok">
              <div>
                <strong>该 Agent CLI 已在追踪列表中</strong>
                <small>{preview.package}</small>
              </div>
              <button
                type="button"
                className="small tint"
                onClick={() => {
                  onClose();
                  onOpenApp(preview.already_tracked_id!);
                }}
              >
                查看详情
              </button>
            </div>
          ) : (
            <>
              <div className="add-mode-tabs" role="group" aria-label="添加方式">
                <button
                  type="button"
                  className={"add-mode-tab" + (!watchOnly ? " active" : "")}
                  disabled={busy}
                  onClick={() => setWatchOnly(false)}
                >
                  全局安装并追踪
                </button>
                <button
                  type="button"
                  className={"add-mode-tab" + (watchOnly ? " active" : "")}
                  disabled={busy}
                  onClick={() => setWatchOnly(true)}
                >
                  仅关注更新
                </button>
              </div>

              {!watchOnly && (
                <div className="gh-mode-row">
                  <span className="gh-section-label mb-0">包管理器</span>
                  <div className="actions">
                    {(preview.available_managers.length > 0
                      ? preview.available_managers
                      : ["npm", "pnpm", "bun"]
                    ).map((m) => (
                      <button
                        key={m}
                        type="button"
                        className={"small " + (manager === m ? "tint" : "")}
                        disabled={busy}
                        onClick={() => setManager(m)}
                      >
                        {m}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {logs.length > 0 && (
                <div className="npm-term" role="log">
                  {logs.map((line, i) => (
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
                <button
                  type="button"
                  className="primary"
                  disabled={busy}
                  onClick={() => void submit()}
                >
                  {installing ? (
                    <LoaderCircle className="animate-spin" size={15} />
                  ) : (
                    <Download size={15} />
                  )}
                  {installing
                    ? "正在执行…"
                    : watchOnly
                      ? "加入关注"
                      : "安装并追踪"}
                </button>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}
