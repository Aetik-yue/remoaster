import React, { useRef, useState } from "react";
import {
  Check,
  Download,
  ExternalLink,
  ImagePlus,
  RefreshCw,
  RotateCcw,
  Trash2,
} from "lucide-react";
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
import { RelayStatusSnapshot, UpdateCheckResult, UpdateDownloadProgress } from "../types";
import { PrecisionSlider, RockerSwitch, SegmentedDeck } from "./HardwareControls";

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
  appVersion: string;
  updateInfo: UpdateCheckResult | null;
  checkingUpdate: boolean;
  updateError: string | null;
  downloadingUpdate: boolean;
  downloadProgress: UpdateDownloadProgress | null;
  onCheckUpdate: () => void;
  onInstallUpdate: () => void;
  onOpenReleasePage: (url?: string) => void;
  relayStatus: RelayStatusSnapshot | null;
  onSaveRelaySettings: (enabled: boolean, customPeers: string[]) => void;
  onOpenEasytierRepo: () => void;
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }
  if (bytes >= 1024) {
    return `${(bytes / 1024).toFixed(0)} KB`;
  }
  return `${bytes} B`;
}

/** Application settings view managing updates, theme mode, and custom background appearance. */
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
  appVersion,
  updateInfo,
  checkingUpdate,
  updateError,
  downloadingUpdate,
  downloadProgress,
  onCheckUpdate,
  onInstallUpdate,
  onOpenReleasePage,
  relayStatus,
  onSaveRelaySettings,
  onOpenEasytierRepo,
}) => {
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const [dragging, setDragging] = useState(false);
  const [customPeersText, setCustomPeersText] = useState("");
  const [peersDirty, setPeersDirty] = useState(false);

  React.useEffect(() => {
    if (!peersDirty && relayStatus) {
      setCustomPeersText(relayStatus.custom_peers.join("\n"));
    }
  }, [relayStatus, peersDirty]);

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
          <div className="page-sub">检查软件更新，以及自定义外观主题、背景图和磨砂可读性效果</div>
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

      <section className="surface-box update-card">
        <div className="surface-head">
          <div className="row" style={{ gap: 8 }}>
            <span className="surface-title">软件版本与自动更新</span>
            <span className="chip mono">当前 v{appVersion || "0.1.7"}</span>
            {updateInfo?.has_update ? (
              <span className="chip amber">发现新版本 v{updateInfo.latest_version}</span>
            ) : updateInfo ? (
              <span className="chip green">
                <Check size={11} /> 已是最新
              </span>
            ) : null}
          </div>

          <div className="row" style={{ gap: 8 }}>
            <button
              type="button"
              className="btn btn-sm"
              disabled={checkingUpdate || downloadingUpdate}
              onClick={onCheckUpdate}
            >
              <RefreshCw size={12} className={checkingUpdate ? "spin-slow" : undefined} />
              {checkingUpdate ? "正在检查..." : "检查更新"}
            </button>

            {updateInfo?.has_update && (
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={downloadingUpdate}
                onClick={onInstallUpdate}
              >
                <Download size={12} />
                {downloadingUpdate
                  ? "正在下载更新..."
                  : updateInfo.installer_size
                  ? `一键下载并安装 (${formatBytes(updateInfo.installer_size)})`
                  : "一键下载并安装"}
              </button>
            )}

            <button
              type="button"
              className="btn btn-ghost btn-sm"
              onClick={() => onOpenReleasePage(updateInfo?.release_url)}
              title="在浏览器中打开发布页面（也可下载便携版 zip）"
            >
              <ExternalLink size={12} /> 发布页
            </button>
          </div>
        </div>

        {downloadingUpdate && downloadProgress && (
          <div className="update-progress-wrap">
            <div className="row" style={{ justifyContent: "space-between", fontSize: 12 }}>
              <span>{downloadProgress.message}</span>
              <span className="mono" style={{ color: "var(--text-secondary)" }}>
                {formatBytes(downloadProgress.downloaded_bytes)}
                {downloadProgress.total_bytes
                  ? ` / ${formatBytes(downloadProgress.total_bytes)}`
                  : ""}
                {downloadProgress.percent !== null
                  ? ` · ${downloadProgress.percent.toFixed(0)}%`
                  : ""}
              </span>
            </div>
            <div className="update-progress-track">
              <div
                className="update-progress-fill"
                style={{ width: `${Math.min(100, Math.max(4, downloadProgress.percent ?? 12))}%` }}
              />
            </div>
          </div>
        )}

        {updateError && (
          <span className="field-hint" style={{ color: "var(--amber, #f59e0b)" }}>
            {updateError}
          </span>
        )}

        {updateInfo?.has_update && updateInfo.release_notes.trim() ? (
          <div className="update-notes-box">{updateInfo.release_notes.trim()}</div>
        ) : (
          <span className="field-hint">
            启动时自动静默检查 GitHub 最新版本；发现新版本后可直接应用内下载安装包并自动拉起升级，无需手动去网页查找。
          </span>
        )}
      </section>

      <section className="surface-box update-card">
        <div className="surface-head">
          <div className="row" style={{ gap: 8 }}>
            <span className="surface-title">跨网备用加速通道（免装驱动）</span>
            {relayStatus?.available ? (
              <span className="chip green">已内置就绪</span>
            ) : (
              <span className="chip amber">缺少组件</span>
            )}
            {relayStatus?.host_active && <span className="chip green">房主通道在线</span>}
            {relayStatus?.guest_active && <span className="chip green">好友通道在线</span>}
          </div>

          <button
            type="button"
            className="btn btn-ghost btn-sm"
            onClick={onOpenEasytierRepo}
            title="EasyTier 开源项目主页（LGPL-3.0）"
          >
            <ExternalLink size={12} /> EasyTier 开源说明
          </button>
        </div>

        <RockerSwitch
          title="默认开启备用加速通道"
          description="直连不通（如手机热点、跨省双层内网）时自动切换内置无驱动通道，无需安装任何第三方软件。"
          checked={relayStatus?.enabled ?? true}
          onChange={(enabled) => {
            const peers = customPeersText
              .split(/\r?\n|,|;/)
              .map((s) => s.trim())
              .filter(Boolean);
            onSaveRelaySettings(enabled, peers);
          }}
        />

        <details className="advanced-fold">
          <summary>自定义加速节点（可选 · 留空使用内置免费节点）</summary>
          <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 10 }}>
            <textarea
              className="hw-textarea mono"
              rows={2}
              placeholder={"示例（每行一个，普通用户留空即可）：\ntcp://你的节点IP:11010"}
              value={customPeersText}
              onChange={(e) => {
                setCustomPeersText(e.target.value);
                setPeersDirty(true);
              }}
            />
            <div className="row" style={{ justifyContent: "space-between" }}>
              <span className="field-hint">
                内置免费社区节点仅作兜底应急（自动省流）；若未来拥堵或想更低延迟，可填入自建 EasyTier 节点地址。
              </span>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => {
                  const peers = customPeersText
                    .split(/\r?\n|,|;/)
                    .map((s) => s.trim())
                    .filter(Boolean);
                  setPeersDirty(false);
                  onSaveRelaySettings(relayStatus?.enabled ?? true, peers);
                }}
              >
                保存节点
              </button>
            </div>
          </div>
        </details>

        <span className="field-hint">
          本功能内置未修改的开源组件 <strong>EasyTier</strong>（LGPL-3.0 协议）作为独立无驱动子进程运行，仅转发端到端加密后的流量，不会创建虚拟网卡或申请管理员权限。
        </span>
      </section>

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
