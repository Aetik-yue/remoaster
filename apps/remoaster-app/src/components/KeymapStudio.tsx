import React, { useState } from "react";
import { RotateCcw } from "lucide-react";
import { KeyboardGamepadMap } from "../types";
import { formatVk, KEYMAP_FIELDS } from "../vkNames";
import { XboxControllerSvg } from "./XboxControllerSvg";

interface KeymapStudioProps {
  keymap: KeyboardGamepadMap;
  listeningKey: keyof KeyboardGamepadMap | null;
  onSelectListeningKey: (key: keyof KeyboardGamepadMap | null) => void;
  onResetDefault: () => void;
}

const KEYMAP_GROUPS: Array<{
  title: string;
  keys: Array<keyof KeyboardGamepadMap>;
}> = [
  { title: "左摇杆", keys: ["ls_up", "ls_down", "ls_left", "ls_right"] },
  { title: "右摇杆", keys: ["rs_up", "rs_down", "rs_left", "rs_right"] },
  { title: "十字键", keys: ["dpad_up", "dpad_down", "dpad_left", "dpad_right"] },
  { title: "功能键", keys: ["btn_a", "btn_b", "btn_x", "btn_y"] },
  { title: "肩键与扳机", keys: ["btn_lb", "btn_rb", "btn_lt", "btn_rt"] },
  { title: "菜单键", keys: ["btn_back", "btn_start"] },
];

/** Visual Xbox 360 keymap studio pairing the flat gamepad graphic with grouped bindings. */
export const KeymapStudio: React.FC<KeymapStudioProps> = ({
  keymap,
  listeningKey,
  onSelectListeningKey,
  onResetDefault,
}) => {
  const [hoveredKey, setHoveredKey] = useState<keyof KeyboardGamepadMap | null>(null);

  const labelByKey = (k: keyof KeyboardGamepadMap) =>
    KEYMAP_FIELDS.find((f) => f.key === k)?.label ?? k;

  const toggleListen = (k: keyof KeyboardGamepadMap) => {
    onSelectListeningKey(listeningKey === k ? null : k);
  };

  return (
    <div className="workspace-scroll fill-height">
      <div className="page-header">
        <div>
          <h1 className="page-title">按键映射</h1>
          <div className="page-sub">
            点击手柄任意按键或右侧对应项后按下键盘键位即可重绑，仅在播放窗口获焦时生效
          </div>
        </div>
        <button type="button" className="btn" onClick={onResetDefault}>
          <RotateCcw size={14} /> 恢复默认
        </button>
      </div>

      <div className="keymap-split">
        <section className="pad-stage">
          <div className="pad-svg-wrap">
            <XboxControllerSvg
              keymap={keymap}
              listeningKey={listeningKey}
              hoveredKey={hoveredKey}
              onSelectKey={toggleListen}
              onHoverKey={setHoveredKey}
            />
          </div>

          <div className={`pad-hint-bar ${listeningKey ? "listening" : ""}`}>
            {listeningKey ? (
              <>
                <span>
                  正在等待按键：<strong>{labelByKey(listeningKey)}</strong>
                </span>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => onSelectListeningKey(null)}
                >
                  取消 (Esc)
                </button>
              </>
            ) : (
              <>
                <span>点击手柄或列表项即可改键</span>
                <span className="field-hint">修改会自动保存</span>
              </>
            )}
          </div>
        </section>

        <section className="keymap-list-col">
          <div className="keymap-groups-scroll">
            {KEYMAP_GROUPS.map((grp) => (
              <div key={grp.title} className="keymap-group">
                <div className="keymap-group-title">{grp.title}</div>
                <div className="keymap-group-grid">
                  {grp.keys.map((k) => {
                    const isListening = listeningKey === k;
                    const isHovered = hoveredKey === k;
                    return (
                      <button
                        key={k}
                        type="button"
                        className={`keymap-row-btn ${isListening ? "listening" : ""} ${
                          isHovered ? "hovered" : ""
                        }`}
                        onClick={() => toggleListen(k)}
                        onMouseEnter={() => setHoveredKey(k)}
                        onMouseLeave={() => setHoveredKey(null)}
                      >
                        <span className="keymap-row-label">{labelByKey(k)}</span>
                        <span className="kbd">{isListening ? "请按键..." : formatVk(keymap[k])}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            ))}
          </div>
        </section>
      </div>
    </div>
  );
};
