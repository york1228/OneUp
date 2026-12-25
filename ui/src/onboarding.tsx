import { useEffect, useRef, useState } from "react";
import { Check, ExternalLink, LoaderCircle, ShieldCheck } from "lucide-react";
import { api, type DeviceCode, type Quota } from "./api";

export const PREFILLED_TOKEN_URL =
  "https://github.com/settings/tokens/new?description=OneUp&scopes=";

type FlowState =
  | { kind: "idle" }
  | { kind: "starting" }
  | { kind: "polling"; code: DeviceCode; copied: boolean }
  | { kind: "authorized"; login: string | null }
  | { kind: "error"; message: string };

export function useDeviceFlow(
  onAuthorized: (login: string | null, quota: Quota) => void | Promise<void>,
) {
  const [state, setState] = useState<FlowState>({ kind: "idle" });
  const runId = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const onDone = useRef(onAuthorized);
  onDone.current = onAuthorized;

  const stop = () => {
    runId.current++;
    if (timer.current) {
      clearTimeout(timer.current);
      timer.current = null;
    }
  };

  useEffect(() => stop, []);

  const cancel = () => {
    stop();
    setState({ kind: "idle" });
  };

  const start = async () => {
    stop();
    const id = ++runId.current;
    setState({ kind: "starting" });
    try {
      const code = await api.startDeviceFlow();
      if (runId.current !== id) return;
      setState({ kind: "polling", code, copied: false });
      const poll = async (interval: number) => {
        if (runId.current !== id) return;
        try {
          const result = await api.pollDeviceFlow(code.device_code, interval);
          if (runId.current !== id) return;
          switch (result.status) {
            case "Pending":
              timer.current = setTimeout(() => void poll(interval), interval * 1000);
              return;
            case "SlowDown":
              timer.current = setTimeout(
                () => void poll(result.interval),
                result.interval * 1000,
              );
              return;
            case "Denied":
              setState({ kind: "error", message: "已取消授权，可随时重试或改用令牌方式。" });
              return;
            case "Expired":
              setState({ kind: "error", message: "授权码已过期，请重新生成。" });
              return;
            case "Authorized":
              setState({ kind: "authorized", login: result.login });
              await onDone.current(result.login, result.quota);
              return;
          }
        } catch (err) {
          if (runId.current !== id) return;
          setState({ kind: "error", message: String(err) });
        }
      };
      timer.current = setTimeout(() => void poll(code.interval), code.interval * 1000);
    } catch (err) {
      if (runId.current !== id) return;
      setState({ kind: "error", message: String(err) });
    }
  };

  const copyAndOpen = async (code: DeviceCode) => {
    let copied = false;
    try {
      await navigator.clipboard?.writeText(code.user_code);
      copied = true;
    } catch {
      copied = false;
    }
    setState((old) =>
      old.kind === "polling" ? { ...old, copied } : old,
    );
    await api.external(code.verification_uri);
  };

  return { state, start, cancel, copyAndOpen };
}

export function DeviceFlowStatus({
  flow,
  compact = false,
  onSwitchToken,
}: {
  flow: ReturnType<typeof useDeviceFlow>;
  compact?: boolean;
  onSwitchToken?: () => void;
}) {
  const { state, copyAndOpen, cancel, start } = flow;
  if (state.kind === "starting") {
    return (
      <div className="ob-device-card" role="status">
        <span className="ob-inline-status">
          <LoaderCircle className="animate-spin" size={16} />
          正在向 GitHub 请求授权码…
        </span>
      </div>
    );
  }
  if (state.kind === "polling") {
    return (
      <div className="ob-device-live" role="status">
        <div className="ob-device-card">
          <div>
            <div className="ob-muted-xs">请在浏览器输入以下 8 位授权码</div>
            <div className="ob-device-code">{state.code.user_code}</div>
          </div>
          <button
            type="button"
            className="small tint ob-pulse"
            onClick={() => void copyAndOpen(state.code)}
          >
            {state.copied ? "已复制 · 去授权" : "复制并去授权"}
            <ExternalLink size={12} />
          </button>
        </div>
        <div className="ob-poll-foot">
          <span className="ob-inline-status">
            <LoaderCircle className="animate-spin" size={13} />
            等待浏览器确认授权…
          </span>
          <button type="button" className="link" onClick={cancel}>
            取消授权
          </button>
        </div>
      </div>
    );
  }
  if (state.kind === "authorized") {
    return (
      <div className="ob-device-ok" role="status">
        <Check size={16} strokeWidth={2.5} />
        <span>
          已绑定 GitHub{state.login ? " (@" + state.login + ")" : ""} · 立享 5,000 次/小时
        </span>
      </div>
    );
  }
  if (state.kind === "error") {
    return (
      <div className="ob-device-err" role="alert">
        <span>{state.message}</span>
        <div className="ob-err-actions">
          <button type="button" className="link" onClick={() => void start()}>
            重试
          </button>
          {onSwitchToken && (
            <button type="button" className="link" onClick={onSwitchToken}>
              改用手动建 Token
            </button>
          )}
        </div>
      </div>
    );
  }
  if (compact) return null;
  return (
    <div className="ob-device-card">
      <div>
        <div className="ob-muted-xs">浏览器授权验证码示例</div>
        <div className="ob-device-code">8F4A - 2C9E</div>
      </div>
      <span className="ob-badge-blue ob-pulse">复制并去授权 ↗</span>
    </div>
  );
}

const steps = ["扫描与确认", "校验与回退", "解锁高额度"];

export function OnboardingModal({
  onClose,
  onJumpToken,
  onAuthorized,
  appCount,
  onScanNow,
}: {
  onClose: () => void;
  onJumpToken: () => void;
  onAuthorized: (login: string | null, quota: Quota) => void | Promise<void>;
  appCount?: number;
  onScanNow?: () => void;
}) {
  const [step, setStep] = useState(0);
  const [authMode, setAuthMode] = useState<"device" | "token">("device");
  const flow = useDeviceFlow(onAuthorized);
  const authorized = flow.state.kind === "authorized";

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        flow.cancel();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [flow, onClose]);

  const dismiss = () => {
    flow.cancel();
    onClose();
  };

  const handlePrimary = () => {
    if (step < 2) {
      setStep(step + 1);
      return;
    }
    if (authorized) {
      dismiss();
      if (appCount === 0 && onScanNow) onScanNow();
      return;
    }
    if (authMode === "device") {
      if (flow.state.kind === "idle" || flow.state.kind === "error") {
        void flow.start();
      } else if (flow.state.kind === "polling") {
        void flow.copyAndOpen(flow.state.code);
      }
    } else {
      dismiss();
      onJumpToken();
    }
  };

  const primaryLabel =
    step < 2
      ? "下一步 →"
      : authorized
        ? appCount === 0 && onScanNow
          ? "立即扫描本机"
          : "开始使用 OneUp"
        : authMode === "device"
          ? flow.state.kind === "polling"
            ? "复制授权码并打开 ↗"
            : flow.state.kind === "starting"
              ? "正在请求授权码…"
              : "立即一键登录 GitHub"
          : "去创建 GitHub Token ↗";

  return (
    <div
      className="overlay"
      onClick={(e) => {
        if (e.target === e.currentTarget) dismiss();
      }}
    >
      <div
        className="modal ob-modal"
        role="dialog"
        aria-modal="true"
        aria-label="欢迎使用 OneUp"
      >
        <div className="ob-head">
          <div className="ob-brand">
            <div className="ob-brand-icon" aria-hidden="true">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none">
                <defs>
                  <linearGradient
                    id="oneupObArrow"
                    x1="12"
                    y1="20"
                    x2="12"
                    y2="4"
                    gradientUnits="userSpaceOnUse"
                  >
                    <stop offset="0%" stopColor="#b45309" />
                    <stop offset="55%" stopColor="#f59e0b" />
                    <stop offset="100%" stopColor="#fde68a" />
                  </linearGradient>
                </defs>
                <path
                  d="M12 19V6M12 6L6.5 11.5M12 6L17.5 11.5"
                  stroke="url(#oneupObArrow)"
                  strokeWidth="2.6"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
            </div>
            <div>
              <div className="ob-brand-title">欢迎使用 OneUp</div>
              <div className="ob-brand-sub">30 秒上手 · 设置页随时可重看</div>
            </div>
          </div>
          <button type="button" className="ghost small" onClick={dismiss}>
            稍后再看
          </button>
        </div>

        <div className="ob-stepper">
          {steps.map((label, i) => (
            <button
              key={label}
              type="button"
              className={"ob-step-tab" + (step === i ? " active" : "")}
              onClick={() => setStep(i)}
            >
              <span className="ob-step-num">{i + 1}</span>
              <span>{label}</span>
            </button>
          ))}
        </div>

        <div className="ob-body">
          {step === 0 && (
            <div className="ob-slide" key="s0">
              <div className="ob-demo-box">
                <div className="ob-demo-toolbar">
                  <span className="ob-demo-title">已追踪的 GitHub 软件</span>
                  <span className="ob-mini-btn">
                    <span className="ob-spinner" />
                    扫描中…
                  </span>
                </div>
                <div className="ob-mini-row ob-row-slide-1">
                  <div className="ob-mini-app">
                    <div
                      className="ob-app-ico"
                      style={{
                        background: "linear-gradient(135deg,#6366f1,#3b82f6)",
                      }}
                    >
                      F
                    </div>
                    <div>
                      <div className="ob-app-name">
                        Filee <span className="ob-tag-fresh">新发现</span>
                      </div>
                      <div className="ob-app-meta">
                        KnifeLemon/Filee · 2.6.0 → v2.8.0
                      </div>
                    </div>
                  </div>
                  <span className="ob-badge-blue ob-pulse">确认来源</span>
                </div>
                <div className="ob-mini-row ob-row-slide-2">
                  <div className="ob-mini-app">
                    <div
                      className="ob-app-ico"
                      style={{
                        background: "linear-gradient(135deg,#0f172a,#334155)",
                      }}
                    >
                      B
                    </div>
                    <div>
                      <div className="ob-app-name">BrimDeck</div>
                      <div className="ob-app-meta">
                        MoFeng2223/BrimDeck · 1.4.3
                      </div>
                    </div>
                  </div>
                  <span className="ob-badge-green">
                    <Check size={11} strokeWidth={2.5} />
                    最新版
                  </span>
                </div>
              </div>
              <div className="ob-slide-title">
                ① 一键扫描本机，确认来源后持续追踪
              </div>
              <div className="ob-slide-desc">
                点「扫描本机」会自动识别电脑里的 GitHub
                软件。新发现的软件只需点一次
                <strong>「确认来源」</strong>防误匹配，之后就能一键查新和更新。
              </div>
              {appCount === 0 && onScanNow && (
                <div className="ob-first-scan-cta">
                  <button
                    type="button"
                    className="primary small"
                    onClick={() => {
                      dismiss();
                      onScanNow();
                    }}
                  >
                    立即扫描本机
                  </button>
                </div>
              )}
            </div>
          )}

          {step === 1 && (
            <div className="ob-slide" key="s1">
              <div className="ob-demo-box">
                <div className="ob-mini-row ob-col">
                  <div className="between w-full">
                    <span className="ob-app-name">正在更新 Filee v2.8.0</span>
                    <span className="ob-badge-green">SHA-256 已通过 ✓</span>
                  </div>
                  <div className="ob-progress-wrap">
                    <div className="ob-progress-head">
                      <span>静默安装模式 · 自动清理安装包</span>
                      <span className="ob-rate">6.4 MB/s</span>
                    </div>
                    <div className="ob-progress-track">
                      <div className="ob-progress-fill" />
                    </div>
                  </div>
                </div>
                <div className="ob-safe-chips">
                  <span className="ob-safe-chip">
                    <ShieldCheck size={13} />
                    安装前自动核对官方校验值
                  </span>
                  <span className="ob-safe-chip">装完自动清理安装包</span>
                </div>
                <div className="ob-rollback-bar">
                  <span>
                    <strong>新版不好用？</strong>
                    点进右侧详情随时撤销上次更新，保留你的设置与数据
                  </span>
                  <span className="ob-rollback-btn">回退旧版</span>
                </div>
              </div>
              <div className="ob-slide-title">
                ② 先校验再静默安装，随时可以一键回退
              </div>
              <div className="ob-slide-desc">
                每次更新都会在本地核对 GitHub 官方 SHA-256
                摘要，默认推荐静默安装。万一新版不习惯，在软件详情里可以一键退回上一版，绝不删改个人配置。
              </div>
            </div>
          )}

          {step === 2 && (
            <div className="ob-slide" key="s2">
              <div className="ob-demo-box">
                <div className="ob-quota-grid">
                  <div className="ob-quota-card">
                    <div className="ob-quota-label">默认 · 免登录</div>
                    <div className="ob-quota-num">60 次 / 小时</div>
                    <div className="ob-quota-desc">
                      装完即用，开代理易与同节点他人共享撞限流
                    </div>
                  </div>
                  <div className="ob-quota-card highlight">
                    <div className="ob-quota-label">
                      免费绑定 GitHub（推荐）
                    </div>
                    <div className="ob-quota-num">5,000 次 / 小时</div>
                    <div className="ob-quota-desc">
                      个人账号独享 · 100% 免费 · 只读公开信息
                    </div>
                  </div>
                </div>

                <div className="ob-auth-tabs">
                  <button
                    type="button"
                    className={
                      "ob-auth-tab" + (authMode === "device" ? " active" : "")
                    }
                    onClick={() => setAuthMode("device")}
                  >
                    方式一：一键登录（15 秒）
                  </button>
                  <button
                    type="button"
                    className={
                      "ob-auth-tab" + (authMode === "token" ? " active" : "")
                    }
                    onClick={() => setAuthMode("token")}
                  >
                    方式二：手动建 Token（30 秒）
                  </button>
                </div>

                {authMode === "device" ? (
                  <div>
                    <DeviceFlowStatus
                      flow={flow}
                      onSwitchToken={() => setAuthMode("token")}
                    />
                    <div className="ob-flow-steps">
                      <div className="ob-flow-pill">
                        <strong>1. 点一键登录</strong>生成 8 位短码
                      </div>
                      <div className="ob-flow-pill">
                        <strong>2. 浏览器粘贴</strong>点一次确认授权
                      </div>
                      <div className="ob-flow-pill">
                        <strong>3. 自动生效</strong>立享 5,000 次/时
                      </div>
                    </div>
                  </div>
                ) : (
                  <div className="ob-flow-steps ob-mt-0">
                    <div className="ob-flow-pill">
                      <strong>1. 一键直达</strong>已填好名称、零敏感权限
                    </div>
                    <div className="ob-flow-pill">
                      <strong>2. 点生成</strong>拉到底点 Generate
                    </div>
                    <div className="ob-flow-pill">
                      <strong>3. 粘回保存</strong>加密存本地凭据库
                    </div>
                  </div>
                )}
              </div>

              <div className="ob-slide-title">
                ③ 软件多或常刷新？免费绑定彻底告别限流
              </div>
              <div className="ob-slide-desc">
                不登录也能先用公开网页兜底查更新；如果你追踪软件较多、常刷新或开着代理，建议花
                15 秒免费绑定 GitHub，额度立即提升 <strong>83 倍</strong>。
              </div>
            </div>
          )}
        </div>

        <div className="ob-foot">
          <div className="ob-dots">
            {steps.map((label, i) => (
              <button
                key={label}
                type="button"
                className={"ob-dot" + (step === i ? " active" : "")}
                aria-label={"第 " + (i + 1) + " 步"}
                onClick={() => setStep(i)}
              />
            ))}
          </div>
          <div className="ob-foot-actions">
            {step === 2 && !authorized && (
              <button type="button" className="ghost small" onClick={dismiss}>
                暂不绑定，先直接用
              </button>
            )}
            {step > 0 && (
              <button
                type="button"
                onClick={() => setStep(step - 1)}
              >
                上一步
              </button>
            )}
            <button
              type="button"
              className="primary"
              disabled={step === 2 && authMode === "device" && flow.state.kind === "starting"}
              onClick={handlePrimary}
            >
              {primaryLabel}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
