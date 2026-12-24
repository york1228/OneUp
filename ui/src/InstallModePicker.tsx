import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Check, ChevronUp } from "lucide-react";
import type { Settings } from "./api";

type Mode = Settings["installer_mode"];
const options = [
  { mode: "Silent", label: "静默安装", hint: "自动完成安装，少点下一步" },
  { mode: "Interactive", label: "弹出向导", hint: "打开安装向导，逐步确认" },
] as const;

export function InstallModePicker({
  value,
  disabled,
  onChange,
}: {
  value: Mode;
  disabled: boolean;
  onChange: (mode: Mode) => void;
}) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const label = options.find((option) => option.mode === value)!.label;

  useLayoutEffect(() => {
    if (open)
      menu.current
        ?.querySelector<HTMLButtonElement>('[aria-checked="true"]')
        ?.focus();
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const dismiss = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", dismiss, true);
    return () => document.removeEventListener("pointerdown", dismiss, true);
  }, [open]);
  const close = () => {
    setOpen(false);
    trigger.current?.focus();
  };

  return (
    <div
      className="install-pref"
      ref={root}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setOpen(false);
      }}
      onKeyDown={(e) => {
        if (open && e.key === "Escape") {
          e.preventDefault();
          close();
        }
      }}
    >
      <button
        type="button"
        className="ghost install-trigger"
        ref={trigger}
        aria-label={`安装方式，当前为${label}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-disabled={disabled}
        onClick={() => !disabled && setOpen(!open)}
      >
        安装方式 · <strong>{label}</strong>
        <ChevronUp aria-hidden />
      </button>
      {open && (
        <div
          id={id}
          ref={menu}
          className="install-menu"
          role="menu"
          aria-label="安装方式"
          onKeyDown={(e) => {
            const items = Array.from(
              e.currentTarget.querySelectorAll("button"),
            );
            const index = items.indexOf(
              document.activeElement as HTMLButtonElement,
            );
            switch (e.key) {
              case "Home":
                items[0].focus();
                break;
              case "End":
                items[items.length - 1].focus();
                break;
              case "ArrowUp":
                items[(index + items.length - 1) % items.length].focus();
                break;
              case "ArrowDown":
                items[(index + 1) % items.length].focus();
                break;
              case "Tab":
                close();
                return;
              default:
                return;
            }
            e.preventDefault();
          }}
        >
          {options.map(({ mode, label, hint }) => (
            <button
              type="button"
              key={mode}
              role="menuitemradio"
              aria-checked={value === mode}
              tabIndex={-1}
              onClick={() => {
                close();
                if (!disabled) onChange(mode);
              }}
            >
              <strong>
                {label}
                {mode === "Silent" && <span>推荐</span>}
                {value === mode && <Check aria-hidden />}
              </strong>
              <small>{hint}</small>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
