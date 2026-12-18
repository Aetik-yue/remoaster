import React, { useRef, useState } from "react";
import { ImagePlus, RotateCcw, Trash2 } from "lucide-react";
import {
  BACKGROUND_PRESETS,
  BackgroundConfig,
  BackgroundFit,
  BackgroundMode,
  buildBackdropMediaStyle,
  getPresetCss,
} from "../background";
import { SEAT_COLOR } from "../constants";
import { ResolvedTheme, ThemePreference } from "../theme";
import { PrecisionSlider, SegmentedDeck } from "./HardwareControls";

interface SettingsViewProps {
  themePref: ThemePreference;
  resolvedTheme: ResolvedTheme;
  onChangeTheme: (pref: ThemePreference) => void;
  bgConfig: BackgroundConfig;
  onChangeBgConfig: (next: BackgroundConfig) => void;
  customImageUrl: string | null;
  onSelectImageFile: (file: File) => void;
  onClearCustomImage: () => void;
  onResetBackground: () => void;
}

/** Application settings view managing theme mode and custom background appearance. */
export const SettingsView: React.FC<SettingsViewProps> = ({
  themePref,
  resolvedTheme,
  onChangeTheme,
  bgConfig,
  onChangeBgConfig,
  customImageUrl,
  onSelectImageFile,
  onClearCustomImage,
  onResetBackground,
}) => {
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [dragging, setDragging] = useState(false);

  const previewMediaStyle = buildBackdropMediaStyle(bgConfig, resolvedTheme, customImageUrl);
  const controlsDisabled =
    bgConfig.mode === "default" || (bgConfig.mode === "image" && !customImageUrl);

  const handleFiles = (files: FileList | null) => {
    const file = files?.[0];
    if (!file) return;
    if (!file.type.startsWith("image/")) return;
    onSelectImageFile(file);
  };

  return (
    <div className="workspace-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">设置</h1>
          <div className="page-sub">自定义外观主题、软件背景图及磨砂可读性效果</div>
        </div>

        <button
          type="button"
          className="btn"
          disabled={bgConfig.mode === "default"}
          onClick={onResetBackground}
        >
          <RotateCcw size={14} /> 恢复默认背景
        </button>
      </div>

      <div className="workbench-split">
        <section className="workbench-col">
          <h2 className="section-heading">主题与背景来源</h2>

          <div className="field">
            <span className="field-label">外观主题</span>
            <SegmentedDeck<ThemePreference>
              value={themePref}
              onChange={onChangeTheme}
              options={[
                { value: "system", label: "跟随系统" },
                { value: "dark", label: "夜间模式" },
                { value: "light", label: "白天模式" },
              ]}
            />
          </div>

          <div className="field">
            <span className="field-label">背景类型</span>
            <SegmentedDeck<BackgroundMode>
              value={bgConfig.mode}
              onChange={(mode) => onChangeBgConfig({ ...bgConfig, mode })}
              options={[
                { value: "default", label: "默认纯色" },
                { value: "preset", label: "柔和渐变" },
                { value: "image", label: "自定义图片" },
              ]}
            />
          </div>

          {bgConfig.mode === "default" && (
            <div className="field-hint" style={{ lineHeight: 1.6 }}>
              当前使用默认纯色基底，与系统主题保持纯粹一致；切换到「柔和渐变」或「自定义图片」即可自定义软件背景。
            </div>
          )}

          {bgConfig.mode === "preset" && (
            <div className="field">
              <span className="field-label">选择渐变氛围</span>
              <div className="bg-preset-grid">
                {BACKGROUND_PRESETS.map((preset) => {
                  const active = bgConfig.presetId === preset.id;
                  return (
                    <button
                      key={preset.id}
                      type="button"
                      className={`bg-preset-card ${active ? "active" : ""}`}
                      onClick={() =>
                        onChangeBgConfig({ ...bgConfig, mode: "preset", presetId: preset.id })
                      }
                    >
                      <span
                        className="bg-preset-swatch"
                        style={{ background: getPresetCss(preset.id, resolvedTheme) }}
                      />
                      <span className="bg-preset-name">{preset.label}</span>
                    </button>
                  );
                })}
              </div>
            </div>
          )}

          {bgConfig.mode === "image" && (
            <>
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
                style={{ display: "none" }}
                onChange={(e) => {
                  handleFiles(e.target.files);
                  e.target.value = "";
                }}
              />

              <div
                role="button"
                tabIndex={0}
                className={`bg-dropzone ${dragging ? "dragging" : ""}`}
                onClick={() => fileInputRef.current?.click()}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    fileInputRef.current?.click();
                  }
                }}
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragging(true);
                }}
                onDragLeave={() => setDragging(false)}
                onDrop={(e) => {
                  e.preventDefault();
                  setDragging(false);
                  handleFiles(e.dataTransfer.files);
                }}
              >
                <ImagePlus size={20} color="var(--accent)" />
                <span className="bg-dropzone-title">
                  {customImageUrl ? "点击或拖入新图片以更换背景" : "点击选择或拖入本地背景图片"}
                </span>
                <span className="field-hint">支持 PNG / JPG / WebP，仅保存在本机</span>
              </div>

              <div className="row" style={{ justifyContent: "space-between" }}>
                <div className="flex-1">
                  <SegmentedDeck<BackgroundFit>
                    value={bgConfig.fit}
                    onChange={(fit) => onChangeBgConfig({ ...bgConfig, fit })}
                    options={[
                      { value: "cover", label: "铺满裁切" },
                      { value: "contain", label: "完整居中" },
                    ]}
                  />
                </div>

                {customImageUrl && (
                  <button
                    type="button"
                    className="btn btn-danger"
                    onClick={onClearCustomImage}
                    title="移除已上传的本地背景图片"
                  >
                    <Trash2 size={14} /> 清除图片
                  </button>
                )}
              </div>
            </>
          )}
        </section>

        <section className="workbench-col with-divider">
          <h2 className="section-heading">可读性与实时预览</h2>

          <div className="bg-preview-box" aria-label="背景效果实时预览">
            {previewMediaStyle && <div className="bg-preview-media" style={previewMediaStyle} />}
            {previewMediaStyle && (
              <div
                className="bg-preview-scrim"
                style={{ opacity: bgConfig.scrimOpacity / 100 }}
              />
            )}
            <div className="bg-preview-foreground">
              <div className="row" style={{ justifyContent: "space-between" }}>
                <span style={{ fontWeight: 600, fontSize: 13 }}>Remoaster 房间界面预览</span>
                <span className="chip green">60.0 fps</span>
              </div>

              <div className="bg-preview-card-sample">
                <span className="row" style={{ gap: 8 }}>
                  <span className="seat-pill" style={{ background: SEAT_COLOR.Seat1 }}>
                    P1
                  </span>
                  <span style={{ fontWeight: 600, fontSize: 12.5 }}>好友玩家 · 局域网直连</span>
                </span>
                <span className="mono" style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                  11.4 ms
                </span>
              </div>
            </div>
          </div>

          <PrecisionSlider
            label="背景模糊度"
            min={0}
            max={24}
            step={1}
            value={bgConfig.blurPx}
            disabled={controlsDisabled}
            onChange={(blurPx) => onChangeBgConfig({ ...bgConfig, blurPx })}
            formatValue={(v) => `${v} px`}
            ticks={[
              { value: 0, label: "清晰 0px" },
              { value: 12, label: "12px" },
              { value: 24, label: "柔和 24px" },
            ]}
          />

          <PrecisionSlider
            label="遮罩调和浓度"
            min={20}
            max={92}
            step={4}
            value={bgConfig.scrimOpacity}
            disabled={controlsDisabled}
            onChange={(scrimOpacity) => onChangeBgConfig({ ...bgConfig, scrimOpacity })}
            formatValue={(v) => `${v}%`}
            ticks={[
              { value: 20, label: "20%" },
              { value: 56, label: "56%" },
              { value: 92, label: "92%" },
            ]}
          />

          {controlsDisabled && (
            <span className="field-hint">选择「柔和渐变」或上传「自定义图片」后即可调节模糊与遮罩</span>
          )}
        </section>
      </div>
    </div>
  );
};
