import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronDown, Eye, EyeOff } from "lucide-react";

export interface HardwareSelectOption<T extends string | number> {
  value: T;
  label: string;
  meta?: string;
}

interface HardwareSelectProps<T extends string | number> {
  value: T | null;
  options: Array<HardwareSelectOption<T>>;
  onChange: (value: T) => void;
  placeholder?: string;
  emptyText?: string;
  disabled?: boolean;
  compact?: boolean;
  ariaLabel?: string;
}

/**
 * Custom dark dropdown rendered inside a document.body portal so parent scroll containers
 * never clip the floating list.
 */
export function HardwareSelect<T extends string | number>({
  value,
  options,
  onChange,
  placeholder = "请选择",
  emptyText = "暂无可选项",
  disabled = false,
  compact = false,
  ariaLabel,
}: HardwareSelectProps<T>) {
  const [open, setOpen] = useState(false);
  const [coords, setCoords] = useState<{ top: number; left: number; width: number; openUp: boolean }>({
    top: 0,
    left: 0,
    width: 240,
    openUp: false,
  });
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);

  const selected = options.find((o) => o.value === value) ?? null;

  const updatePosition = () => {
    const el = triggerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const spaceBelow = window.innerHeight - rect.bottom;
    const spaceAbove = rect.top;
    const openUp = spaceBelow < 210 && spaceAbove > spaceBelow;
    setCoords({
      top: openUp ? rect.top - 4 : rect.bottom + 4,
      left: Math.max(8, Math.min(rect.left, window.innerWidth - Math.max(rect.width, 180) - 8)),
      width: Math.max(rect.width, compact ? 156 : rect.width),
      openUp,
    });
  };

  useLayoutEffect(() => {
    if (open) {
      updatePosition();
    }
  }, [open, options.length]);

  useEffect(() => {
    if (!open) return;
    const onDocDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (triggerRef.current?.contains(target) || menuRef.current?.contains(target)) {
        return;
      }
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    const onScrollOrResize = (e: Event) => {
      if (menuRef.current && e.target instanceof Node && menuRef.current.contains(e.target)) {
        return;
      }
      setOpen(false);
    };

    document.addEventListener("mousedown", onDocDown);
    window.addEventListener("keydown", onKey);
    window.addEventListener("scroll", onScrollOrResize, true);
    window.addEventListener("resize", onScrollOrResize);

    return () => {
      document.removeEventListener("mousedown", onDocDown);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("scroll", onScrollOrResize, true);
      window.removeEventListener("resize", onScrollOrResize);
    };
  }, [open]);

  return (
    <div className="hw-select-wrap">
      <button
        ref={triggerRef}
        type="button"
        className={`hw-select-trigger ${compact ? "compact" : ""}`}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={ariaLabel}
        disabled={disabled}
        onClick={() => setOpen((prev) => !prev)}
      >
        <span className="hw-select-value">
          <span className="hw-select-main">{selected ? selected.label : placeholder}</span>
          {selected?.meta && <span className="hw-select-sub">{selected.meta}</span>}
        </span>
        <ChevronDown
          size={14}
          style={{
            flexShrink: 0,
            color: "var(--text-secondary)",
            transform: open ? "rotate(180deg)" : "rotate(0deg)",
            transition: "transform 0.14s ease",
          }}
        />
      </button>

      {open &&
        createPortal(
          <div
            ref={menuRef}
            className="hw-select-menu"
            role="listbox"
            style={{
              top: coords.openUp ? undefined : coords.top,
              bottom: coords.openUp ? window.innerHeight - coords.top : undefined,
              left: coords.left,
              width: coords.width,
            }}
          >
            {options.length === 0 ? (
              <div className="hw-select-empty">{emptyText}</div>
            ) : (
              options.map((opt) => {
                const isSelected = opt.value === value;
                return (
                  <button
                    key={String(opt.value)}
                    type="button"
                    role="option"
                    aria-selected={isSelected}
                    className={`hw-select-option ${isSelected ? "selected" : ""}`}
                    onClick={() => {
                      onChange(opt.value);
                      setOpen(false);
                    }}
                  >
                    <span className="hw-select-opt-left">
                      <span className="hw-select-opt-dot" />
                      <span className="hw-select-opt-label" title={opt.label}>
                        {opt.label}
                      </span>
                    </span>
                    {opt.meta && <span className="hw-select-opt-meta">{opt.meta}</span>}
                  </button>
                );
              })
            )}
          </div>,
          document.body
        )}
    </div>
  );
}

interface ToggleRowProps {
  title: string;
  description?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
}

/** Clean borderless toggle row matching native desktop settings panels. */
export const RockerSwitch: React.FC<ToggleRowProps> = ({
  title,
  description,
  checked,
  onChange,
  disabled = false,
}) => {
  return (
    <div className="toggle-row">
      <div className="toggle-info">
        <span className="toggle-title">{title}</span>
        {description && <span className="toggle-desc">{description}</span>}
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={title}
        disabled={disabled}
        className={`switch-btn ${checked ? "on" : ""}`}
        onClick={() => onChange(!checked)}
      >
        <span className="switch-thumb" />
      </button>
    </div>
  );
};

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
}

interface SegmentedDeckProps<T extends string> {
  value: T;
  options: Array<SegmentedOption<T>>;
  onChange: (value: T) => void;
  columns?: number;
}

/** Single-line segmented pill control without heavy outer card borders. */
export function SegmentedDeck<T extends string>({
  value,
  options,
  onChange,
  columns,
}: SegmentedDeckProps<T>) {
  return (
    <div
      className="seg-pill"
      role="radiogroup"
      style={{
        gridTemplateColumns: `repeat(${columns ?? options.length}, minmax(0, 1fr))`,
      }}
    >
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            role="radio"
            aria-checked={active}
            className={`seg-pill-btn ${active ? "active" : ""}`}
            onClick={() => onChange(opt.value)}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

export interface SliderTick {
  value: number;
  label: string;
}

interface PrecisionSliderProps {
  label: string;
  min: number;
  max: number;
  step: number;
  value: number;
  onChange: (value: number) => void;
  formatValue: (value: number) => string;
  ticks?: SliderTick[];
  disabled?: boolean;
}

/** Inline range slider with proportional scale ticks and tabular numeric readout. */
export const PrecisionSlider: React.FC<PrecisionSliderProps> = ({
  label,
  min,
  max,
  step,
  value,
  onChange,
  formatValue,
  ticks,
  disabled = false,
}) => {
  const pct = Math.max(0, Math.min(100, ((value - min) / (max - min)) * 100));

  return (
    <div className={`slider-inline ${disabled ? "disabled" : ""}`}>
      <div className="slider-head">
        <span className="field-label">{label}</span>
        <span className="slider-value">{formatValue(value)}</span>
      </div>
      <div className="slider-track-wrap">
        <div className="slider-rail">
          <div className="slider-fill" style={{ width: `${pct}%` }} />
        </div>
        <input
          type="range"
          className="slider-native"
          min={min}
          max={max}
          step={step}
          value={value}
          disabled={disabled}
          aria-label={label}
          onChange={(e) => onChange(Number(e.target.value))}
        />
      </div>
      {ticks && ticks.length > 0 && (
        <div className="slider-ticks">
          {ticks.map((t) => {
            const tickPct = Math.max(0, Math.min(100, ((t.value - min) / (max - min)) * 100));
            const edgeClass = tickPct <= 2 ? "start" : tickPct >= 98 ? "end" : "";
            return (
              <span
                key={t.value}
                className={`slider-tick ${edgeClass}`}
                style={{ left: `${tickPct}%` }}
              >
                {t.label}
              </span>
            );
          })}
        </div>
      )}
    </div>
  );
};

interface PinInputProps {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  ariaLabel?: string;
}

/** Masked PIN input with inline visibility toggle. */
export const PinInput: React.FC<PinInputProps> = ({
  value,
  onChange,
  placeholder = "4 位密码",
  ariaLabel = "房间 PIN 密码",
}) => {
  const [visible, setVisible] = useState(false);

  return (
    <div className="input-box">
      <input
        type={visible ? "text" : "password"}
        className="hw-input has-action mono"
        placeholder={placeholder}
        aria-label={ariaLabel}
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
      <button
        type="button"
        className="input-eye-btn"
        onClick={() => setVisible((v) => !v)}
        aria-label={visible ? "隐藏密码" : "显示密码"}
        title={visible ? "隐藏密码" : "显示密码"}
      >
        {visible ? <EyeOff size={14} /> : <Eye size={14} />}
      </button>
    </div>
  );
};
