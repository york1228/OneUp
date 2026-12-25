import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { confirm } from "@tauri-apps/plugin-dialog";
import { FolderOpen, RotateCcw, Trash2 } from "lucide-react";
import {
  api,
  type Progress,
  type RollbackInfo,
  type RollbackResult,
  type RollbackUsage,
  type Row,
  type Run,
} from "./api";
import { DownloadRates } from "./speed";
import { reason, size } from "./state";

export function isValidRollback(info: RollbackInfo | null | undefined): info is RollbackInfo {
  return Boolean(
    info?.generation &&
      info.from_version &&
      info.expires_at * 1000 > Date.now(),
  );
}

export function RollbackButton({
  info,
  disabled,
  onSelect,
}: {
  info: RollbackInfo | null;
  disabled: boolean;
  onSelect: (info: RollbackInfo) => void;
}) {
  const [, refresh] = useState(0);
  useEffect(() => {
    if (!info) return;
    const delay = info.expires_at * 1000 - Date.now();
    if (delay <= 0) return;
    const id = window.setTimeout(() => refresh((n) => n + 1), delay + 1);
    return () => clearTimeout(id);
  }, [info]);
  if (!isValidRollback(info)) return null;
  return (
    <button disabled={disabled} onClick={() => onSelect(info)}>
      <RotateCcw />
      回退到 v{info.from_version}
    </button>
  );
}

type Phase =
  | { status: "Confirm" }
  | { status: "Running"; progress: Progress; rate?: string }
  | { status: "Failed"; reason: string }
  | Exclude<RollbackResult, { status: "Completed" }>;

function rollbackError(error: unknown) {
  const message = String(error).split(": ")[0];
  if (/[\u4e00-\u9fff]/.test(message)) return message;
  const explanation = reason(String(error));
  return /[\u4e00-\u9fff]/.test(explanation)
    ? explanation
    : "无法完成回退，请关闭软件并检查备份目录是否可用。";
}

function Stage({
  progress: p,
  rate,
  installer,
}: {
  progress: Progress;
  rate?: string;
  installer: boolean;
}) {
  const label: Partial<Record<Progress["stage"], string>> = {
    Queued: installer ? "正在准备旧版安装包" : "正在准备回退",
    Downloading: "正在下载旧版安装包",
    VerifyingChecksum: installer ? "正在校验旧版安装包" : "正在校验回退备份",
    StoppingProcess: installer ? "正在卸载当前版本" : "正在关闭软件",
    BackingUp: "正在备份当前版本",
    Installing: "正在恢复旧版程序",
    VerifyingInstall: "正在确认版本",
    CleaningUp: "正在清理临时文件",
  };
  const download = p.stage === "Downloading";
  const pct =
    download && p.total_bytes
      ? Math.round((100 * (p.downloaded_bytes ?? 0)) / p.total_bytes)
      : null;
  return (
    <div role="status" className="my-4">
      <p>
        {label[p.stage] ?? "正在回退"}
        {pct != null && " · " + pct + "%"}
      </p>
      <div
        role="progressbar"
        aria-label={label[p.stage]}
        aria-valuenow={pct ?? undefined}
        className="my-2 h-1.5 rounded-full overflow-hidden bg-slate-200/80 dark:bg-slate-700/70"
      >
        <div
          className={
            "h-full rounded-full bg-gradient-to-r from-blue-500 to-indigo-500 transition-all duration-300" +
            (pct == null ? " shimmer" : "")
          }
          style={pct == null ? undefined : { width: pct + "%" }}
        />
      </div>
      {download && (
        <small>
          {size(p.downloaded_bytes ?? 0)}
          {p.total_bytes ? " / " + size(p.total_bytes) : ""} ·{" "}
          {rate ?? "正在计算速度…"}
        </small>
      )}
    </div>
  );
}

export function RollbackBody({
  name,
  version,
  installer,
  phase,
  disabled,
  close,
  start,
  open,
}: {
  name: string;
  version: string;
  installer: boolean;
  phase: Phase;
  disabled: boolean;
  close: () => void;
  start: (token: string | null) => void;
  open: () => void;
}) {
  const running = phase.status === "Running";
  return (
    <div className="drawerbody">
      {phase.status === "Confirm" && (
        <>
          <h3>
            将 {name} 回退到 v{version}？
          </h3>
          <p>
            仅恢复程序本身，保留你的设置与数据。如果新版更改了配置格式，回退后可能需要手动调整个别设置。
          </p>
          <p>这份备份只能使用一次。回退后仍可选择更新到新版。</p>
        </>
      )}
      {running && <Stage installer={installer} {...phase} />}
      {phase.status === "ConfirmUninstall" && (
        <>
          <h3>需要先卸载当前版本</h3>
          <p>
            {name}{" "}
            的安装程序不支持直接降级。旧版安装包已下载并校验，确认后将先卸载当前版本，再安装
            v{version}。
          </p>
          <p className="amber">
            卸载时请保留用户数据，不要勾选删除设置或个人文件。
          </p>
        </>
      )}
      {(phase.status === "Failed" || phase.status === "Interrupted") && (
        <p role="alert" className="danger">
          {rollbackError(phase.reason)}
        </p>
      )}
      {"installer" in phase && (
        <>
          <p>旧版安装包保留在</p>
          <code className="block break-all select-text">{phase.installer}</code>
          <button className="link my-3" disabled={disabled} onClick={open}>
            <FolderOpen />
            打开安装包位置
          </button>
        </>
      )}
      {!running && (
        <div className="actions justify-end mt-5">
          <button disabled={disabled} onClick={close}>
            {phase.status === "Confirm" || phase.status === "ConfirmUninstall"
              ? "取消"
              : "关闭"}
          </button>
          {phase.status === "Confirm" && (
            <button
              className="primary"
              disabled={disabled}
              onClick={() => start(null)}
            >
              确认回退
            </button>
          )}
          {phase.status === "ConfirmUninstall" && (
            <button
              className="primary"
              disabled={disabled}
              onClick={() => start(phase.confirmation)}
            >
              卸载并安装旧版
            </button>
          )}
        </div>
      )}
    </div>
  );
}

export function RollbackDialog({
  row,
  info,
  disabled,
  run,
  close,
  onRollback,
}: {
  row: Row;
  info: RollbackInfo;
  disabled: boolean;
  run: Run;
  close: () => void;
  onRollback: () => Promise<void>;
}) {
  const { id, name, mode } = row.binding;
  const [phase, setPhase] = useState<Phase>({ status: "Confirm" });
  const start = (token: string | null) =>
    run("回退", async () => {
      const rates = new DownloadRates();
      let progress: Progress = { id, stage: "Queued" };
      const render = () =>
        setPhase({
          status: "Running",
          progress,
          rate: rates.sample(performance.now())[id],
        });
      render();
      let unlisten: (() => void) | undefined;
      const timer = window.setInterval(render, 500);
      let result: RollbackResult;
      try {
        unlisten = await listen<Progress>(
          "oneup://rollback-progress",
          ({ payload }) => {
            if (payload.id !== id) return;
            progress = payload;
            rates.observe(progress, performance.now());
            render();
          },
        );
        result = await api.rollback(id, info.generation, token);
      } catch (e) {
        const message = rollbackError(e);
        setPhase(
          token && phase.status === "ConfirmUninstall"
            ? {
                status: "Interrupted",
                installer: phase.installer,
                reason: message,
              }
            : { status: "Failed", reason: message },
        );
        return;
      } finally {
        clearInterval(timer);
        unlisten?.();
      }
      if (result.status !== "Completed") {
        setPhase(result);
        if (result.status === "Interrupted") await onRollback();
        return;
      }
      close();
      await onRollback();
      return name + " 已回退到 v" + result.version.replace(/^v/i, "");
    });
  return (
    <RollbackBody
      {...{ name, phase, disabled, close, start }}
      version={info.from_version}
      installer={mode === "UserInstaller" || mode === "SystemInstaller"}
      open={() => run("打开安装包位置", () => api.explorer("rollback", id))}
    />
  );
}

export function BackupStorage({
  usage,
  clear,
  onOpenApp,
}: {
  usage: RollbackUsage;
  clear: () => void;
  onOpenApp?: (appId: string, kind?: string) => void;
}) {
  const items = usage.items ?? [];
  return (
    <div className="backup-storage mt-4">
      <div className="between">
        <div>
          <strong>
            回退备份 · {size(usage.size_bytes)}（{usage.app_count} 款软件）
          </strong>
          <small className="block">
            这里用于查看和管理备份占用的磁盘空间；如需回退某款软件、Agent CLI 或 AI Skill，请在对应列表点开右侧详情。每项只保留上次更新前的版本，14
            天后自动清理。
          </small>
        </div>
        <button disabled={!usage.app_count} onClick={clear}>
          <Trash2 />
          清空回退备份
        </button>
      </div>
      {items.length > 0 && (
        <div className="backup-list">
          {items.map((item) => (
            <div className="backup-row" key={(item.kind ?? "app") + ":" + item.app_id}>
              <div className="min-w-0">
                <strong className="backup-name">
                  {item.app_name}{" "}
                  {item.kind === "cli" && (
                    <span className="skill-source-tag">Agent CLI</span>
                  )}
                  {item.kind === "skill" && (
                    <span className="skill-link-tag">AI Skill</span>
                  )}
                </strong>
                <small className="backup-meta">
                  可回退至{" "}
                  {/^\d/.test(item.from_version)
                    ? "v" + item.from_version.replace(/^v/i, "")
                    : item.from_version}{" "}
                  · {size(item.size_bytes)}
                </small>
              </div>
              {onOpenApp && (
                <button
                  type="button"
                  className="small tint"
                  onClick={() => onOpenApp(item.app_id, item.kind)}
                >
                  前往回退 →
                </button>
              )}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export async function clearBackups(
  show: (usage: RollbackUsage) => void,
  ask = confirm,
  clear = api.clearRollbacks,
) {
  if (
    !(await ask(
      "清空后就无法回退到上一个版本。已安装的软件、设置和数据不受影响。",
      {
        title: "清空回退备份？",
        kind: "warning",
        okLabel: "清空",
        cancelLabel: "取消",
      },
    ))
  )
    return;
  await clear();
  show({ app_count: 0, size_bytes: 0 });
  return "已清空回退备份";
}
