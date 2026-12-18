import React from "react";
import { KeyboardGamepadMap } from "../types";
import { formatVk, KEYMAP_FIELDS } from "../vkNames";

interface XboxControllerSvgProps {
  keymap: KeyboardGamepadMap;
  listeningKey: keyof KeyboardGamepadMap | null;
  hoveredKey: keyof KeyboardGamepadMap | null;
  onSelectKey: (key: keyof KeyboardGamepadMap) => void;
  onHoverKey: (key: keyof KeyboardGamepadMap | null) => void;
}

function shortVk(vk: number): string {
  const s = formatVk(vk);
  if (s === "Backspace") return "Bksp";
  if (s === "Space") return "Spc";
  if (s === "Enter") return "Ent";
  if (s.length > 6) return s.slice(0, 5);
  return s;
}

function labelFor(key: keyof KeyboardGamepadMap): string {
  return KEYMAP_FIELDS.find((f) => f.key === key)?.label ?? key;
}

/** Theme-aware flat graphic gamepad illustration mapping all 22 virtual Xbox 360 bindings. */
export const XboxControllerSvg: React.FC<XboxControllerSvgProps> = ({
  keymap,
  listeningKey,
  hoveredKey,
  onSelectKey,
  onHoverKey,
}) => {
  const renderKeyNode = (
    keyName: keyof KeyboardGamepadMap,
    x: number,
    y: number,
    w: number,
    h: number,
    prefix?: string,
    accentColor?: string
  ) => {
    const isListening = listeningKey === keyName;
    const isHovered = hoveredKey === keyName;
    const fill = isListening
      ? "var(--accent-soft)"
      : isHovered
      ? "var(--pad-node-hover)"
      : "var(--pad-node)";
    const stroke = isListening
      ? "var(--accent)"
      : isHovered
      ? "var(--text-primary)"
      : accentColor ?? "var(--pad-node-stroke)";

    const vkText = isListening ? "..." : shortVk(keymap[keyName]);

    return (
      <g
        key={keyName}
        className="pad-hotspot"
        role="button"
        tabIndex={0}
        aria-label={`${labelFor(keyName)}: ${formatVk(keymap[keyName])}`}
        onClick={() => onSelectKey(keyName)}
        onMouseEnter={() => onHoverKey(keyName)}
        onMouseLeave={() => onHoverKey(null)}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onSelectKey(keyName);
          }
        }}
      >
        <title>{`${labelFor(keyName)} → ${formatVk(keymap[keyName])}`}</title>
        <rect
          x={x - w / 2}
          y={y - h / 2}
          width={w}
          height={h}
          rx={Math.min(6, h / 2)}
          fill={fill}
          stroke={stroke}
          strokeWidth={isListening ? 2 : 1.2}
        />
        {prefix ? (
          <text
            x={x}
            y={y + 3.5}
            textAnchor="middle"
            fontSize="10"
            fontFamily="var(--font-mono)"
            fontWeight="700"
            fill={isListening ? "var(--accent-text)" : "var(--text-primary)"}
          >
            <tspan fill={accentColor ?? "var(--text-secondary)"}>{prefix}</tspan>
            <tspan> {vkText}</tspan>
          </text>
        ) : (
          <text
            x={x}
            y={y + 3.5}
            textAnchor="middle"
            fontSize="10"
            fontFamily="var(--font-mono)"
            fontWeight="700"
            fill={isListening ? "var(--accent-text)" : "var(--text-primary)"}
          >
            {vkText}
          </text>
        )}
      </g>
    );
  };

  return (
    <svg className="pad-svg" viewBox="0 0 560 340" role="img" aria-label="Xbox 360 手柄映射图">
      {/* Bumpers & Triggers */}
      {renderKeyNode("btn_lt", 128, 20, 74, 22, "LT")}
      {renderKeyNode("btn_lb", 128, 46, 92, 22, "LB")}
      {renderKeyNode("btn_rt", 432, 20, 74, 22, "RT")}
      {renderKeyNode("btn_rb", 432, 46, 92, 22, "RB")}

      {/* Flat Controller Silhouette */}
      <path
        d="M 140 66 C 195 58, 365 58, 420 66 C 464 72, 490 106, 504 178 C 516 242, 508 318, 466 332 C 430 342, 402 316, 384 296 C 350 292, 210 292, 176 296 C 158 316, 130 342, 94 332 C 52 318, 44 242, 56 178 C 70 106, 96 72, 140 66 Z"
        fill="var(--pad-body)"
        stroke="var(--pad-body-stroke)"
        strokeWidth="1.5"
      />

      {/* Center Home Accent */}
      <circle
        cx="280"
        cy="124"
        r="14"
        fill="var(--pad-well)"
        stroke="var(--pad-body-stroke)"
        strokeWidth="1.2"
      />
      <circle cx="280" cy="124" r="5" fill="var(--accent)" />

      {/* Back & Start */}
      {renderKeyNode("btn_back", 242, 166, 46, 21, "BK")}
      {renderKeyNode("btn_start", 318, 166, 46, 21, "ST")}

      {/* Left Stick */}
      <g>
        <circle cx="146" cy="146" r="52" fill="var(--pad-well)" />
        <circle cx="146" cy="146" r="12" fill="var(--pad-stick-cap)" />
        {renderKeyNode("ls_up", 146, 112, 34, 20)}
        {renderKeyNode("ls_down", 146, 180, 34, 20)}
        {renderKeyNode("ls_left", 110, 146, 34, 20)}
        {renderKeyNode("ls_right", 182, 146, 34, 20)}
      </g>

      {/* D-Pad */}
      <g>
        <circle cx="202" cy="236" r="44" fill="var(--pad-well)" />
        <rect x="190" y="208" width="24" height="56" rx="4" fill="var(--pad-dpad)" />
        <rect x="174" y="224" width="56" height="24" rx="4" fill="var(--pad-dpad)" />
        {renderKeyNode("dpad_up", 202, 208, 30, 20)}
        {renderKeyNode("dpad_down", 202, 264, 30, 20)}
        {renderKeyNode("dpad_left", 172, 236, 30, 20)}
        {renderKeyNode("dpad_right", 232, 236, 30, 20)}
      </g>

      {/* Right Stick */}
      <g>
        <circle cx="358" cy="236" r="52" fill="var(--pad-well)" />
        <circle cx="358" cy="236" r="12" fill="var(--pad-stick-cap)" />
        {renderKeyNode("rs_up", 358, 202, 34, 20)}
        {renderKeyNode("rs_down", 358, 270, 34, 20)}
        {renderKeyNode("rs_left", 322, 236, 34, 20)}
        {renderKeyNode("rs_right", 394, 236, 34, 20)}
      </g>

      {/* ABXY */}
      <g>
        <circle cx="418" cy="146" r="52" fill="var(--pad-well)" />
        {renderKeyNode("btn_y", 418, 108, 48, 23, "Y", "var(--abxy-y)")}
        {renderKeyNode("btn_a", 418, 184, 48, 23, "A", "var(--abxy-a)")}
        {renderKeyNode("btn_x", 374, 146, 48, 23, "X", "var(--abxy-x)")}
        {renderKeyNode("btn_b", 462, 146, 48, 23, "B", "var(--abxy-b)")}
      </g>
    </svg>
  );
};
