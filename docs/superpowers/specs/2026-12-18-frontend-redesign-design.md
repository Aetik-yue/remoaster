# Remoaster 前端视觉与交互重塑设计说明书

- **日期**：2026-12-18
- **适用范围**：`apps/remoaster-app`（React + TypeScript 前端界面、CSS 设计系统、Tauri 无边框窗口与能力权限配置）
- **视觉定位**：精密硬件控制台风格（Precision Broadcast & Co-op Arcade Console）——深炭黑亚光铝材面板、信号橙核心动作色、P1～P4 玩家专属灯环、全自研硬件感控件与图形化手柄键位映射工作台。

---

## 1. 设计目标与边界

### 1.1 核心目标
1. **彻底重构视觉识别**：替换当前暗蓝灰渐变卡片与原生浏览器表单控件，建立统一的“专业推流机架 + 本地同乐主机”桌面软件质感。
2. **一体化无边框桌面窗口**：移除默认系统标题栏，整合窗口控制键、品牌铭牌与硬件总线自检状态栏（ViGEmBus、GPU 编码器、设备刷新）。
3. **重构信息层级与空间利用率**：针对 `1120×760`（最小 `900×640`）桌面视口采用「左侧机架导航轨 + 右侧主工作台 + 底部固定启动坞」架构（方案 A），减少长表单滚动并强化运行态操控效率。
4. **图形化键位映射与引导式连接**：为「键盘模拟 Xbox 360 手柄」提供交互式 SVG 手柄总成热区绑定，为 STUN 口令打洞提供分步引导与即时复制反馈。

### 1.2 功能保留与不变量
- 完整保留 `apps/remoaster-app/src/App.tsx` 中全部 Tauri IPC 命令调用、`session-event` 事件监听、剪贴板 `RM1:H:` / `RM1:G:` 自动识别、`ViGEmBus` 安装指引、`ProcessExited` 自动静音切换提示、以及连接状态下键位变更热同步到 `guest_set_keyboard_gamepad` 的逻辑。
- 不修改底层 Rust 媒体/网络/输入/会话核心 crates，仅按需调整 Tauri 窗口配置（`tauri.conf.json`）与桌面权限（`capabilities/default.json`）。

---

## 2. 视觉 Token 与字体规范

### 2.1 色彩 Token（全亚光炭黑 + 信号指示色）
| Token | 色值 | 用途 |
| :--- | :--- | :--- |
| `--bg-chassis` | `#111214` | 窗口底座背景（同步配置 `tauri.conf.json` `backgroundColor` 防首帧闪白） |
| `--bg-panel` | `#181a1e` | 左侧机架导航轨、顶栏、模块化面板背景 |
| `--bg-elevated` | `#202329` | 机械键帽、下拉触发框、次级卡片表面 |
| `--bg-inset` | `#0c0d0f` | 凹陷输入框、数字读数井、口令文本区、滑动轨道底槽 |
| `--border-hairline` | `rgba(255, 255, 255, 0.08)` | 常规面板与控件细分隔线 |
| `--border-machined` | `rgba(255, 255, 255, 0.14)` | 聚焦边框、物理切角外框 |
| `--text-primary` | `#f2f1ed` | 主标题、读数、关键按钮文字 |
| `--text-secondary` | `#9c9b96` | 次级说明、标签名称 |
| `--text-dim` | `#63625e` | 微型铭牌编号、占位提示 |
| `--signal-orange` | `#ff5b1f` | 主 CTA（开启房间）、当前激活标签指示、滑块进度填充 |
| `--signal-mint` | `#16c784` | 就绪灯、联机在线、键鼠权限启用、打洞连接 CTA |
| `--signal-amber` | `#f59e0b` | 驱动警告、NAT 诊断警示、通知提醒 |
| `--signal-crimson` | `#ef4444` | 紧急收回键鼠、踢出玩家、断开连接、错误提示 |

### 2.2 P1～P4 席位专属灯环色
- `Seat1 (P1)`: `#ff5b1f`（信号橙）
- `Seat2 (P2)`: `#22d3ee`（电弧青）
- `Seat3 (P3)`: `#16c784`（翠绿）
- `Seat4 (P4)`: `#a78bfa`（霓虹紫）

### 2.3 离线桌面字体栈
- **标题 / 机架铭牌 / 席位编号**：`"Bahnschrift", "DIN Alternate", "Segoe UI Variable Display", "Microsoft YaHei UI", sans-serif`
- **正文 / 控件标签**：`"Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", system-ui, sans-serif`
- **遥测读数 / 端口 / `RM1:` 口令 / 按键帽**：`"Cascadia Mono", "Cascadia Code", "Consolas", monospace`，配合 `font-variant-numeric: tabular-nums` 保证实时刷新数字对齐不跳动。

---

## 3. 桌面壳层与空间框架（方案 A）

### 3.1 Tauri 无边框窗口与权限
- `apps/remoaster-app/src-tauri/tauri.conf.json`：
  - `app.windows[0]` 设置 `"decorations": false`、`"shadow": true`、`"theme": "Dark"`、`"backgroundColor": "#111214"`，保持 `width: 1120`、`height: 760`、`minWidth: 900`、`minHeight: 640`。
- `apps/remoaster-app/src-tauri/capabilities/default.json`：
  - 在 `permissions` 中增加 `"core:window:allow-minimize"`、`"core:window:allow-maximize"`、`"core:window:allow-unmaximize"`、`"core:window:allow-toggle-maximize"`、`"core:window:allow-close"`、`"core:window:allow-start-dragging"`。

### 3.2 顶部一体化标题栏（`TitleBar.tsx`，固定高度 44px）
- **左区（带 `data-tauri-drag-region`）**：正方形金属质感 `R` 蚀刻徽标 + `REMOASTER` 字标 + 微型状态副标 `ZERO-SERVER P2P CONSOLE`。
- **中右总线区**：
  - `ViGEmBus` 硬件状态胶囊（绿色常亮表示就绪；未安装呈琥珀色可点击展开/收起安装引导条）。
  - GPU 编码器状态胶囊（展示探测到的硬件名称及 `GPU 零拷贝` / 回退模式）。
  - `刷新设备` 图标按钮（触发 `loadDiagnostics(false)` 并带旋转微动效）。
- **右侧窗口控制组（非拖曳区）**：最小化、最大化/还原（监听 `onResized` 实时同步图标状态）、关闭按钮（悬浮绯红底高亮）。双击标题栏空白拖曳区可切换最大化。

### 3.3 左侧机架导航轨（`ConsoleRail.tsx`，宽 204px；窗口 `< 980px` 收窄为 68px 图标轨）
- 三个模式切换拨片：
  - `HOST`：开房控制台（运行中显示脉冲 `ON AIR` 指示点）
  - `GUEST`：加入房间（已连接显示脉冲 `LIVE` 指示点）
  - `KEYMAP`：手柄键位映射
- 底部 **实时会话微型监视卡**：
  - 当 `hostStatus?.running` 为真时，显示房间名、`FPS · Mbps` 与一键 `紧急收回` 快捷按钮；
  - 当 `guestStatus?.connected` 为真时，显示房间名、分配席位（`P1..P4`）与 `RTT`、一键 `断开` 快捷按钮；
  - 空闲时显示当前核心链路摘要（例如默认端口与硬件就绪状态）。

### 3.4 全局上下文提示条（`AlertRail`）
位于主工作区顶部，按需渲染：
1. `ViGEmBus` 安装引导条（带 `打开官方下载页` 按钮）。
2. 全局 `banner`（`info` / `warn` / `error` 状态色条 + 关闭按钮）。
3. 剪贴板 `RM1:H:` / `RM1:G:` 自动识别提示条（一键导入并跳转对应视图或忽略）。

---

## 4. 自研硬件感基础控件库（`HardwareControls.tsx`）

1. **`HardwareSelect`**：
   - 替换所有原生 `<select>`。采用凹陷按键触发器 + 绝对定位暗色弹层列表；支持每项显示主名称（如显示器名称、窗口标题、进程名）与次级徽标/副标签（如 `1920×1080 · 虚拟屏`、`PID 1234`），支持键盘 `Escape` 与点击外部自动关闭，以及选中态信号橙标点。
2. **`RockerSwitch`**：
   - 替换所有原生 `<input type="checkbox">`。包含凹槽轨道、金属滑块与状态 LED 点，支持完整 `aria-checked` 与键盘空格/回车操作。
3. **`SegmentedDeck`**：
   - 机械按键式分段单选器，支持主标签 + 可选副说明文字（如 `720p60 / 推荐最低延迟`、`720p120 / 高刷动作`、`1080p60 / 高清画质`）。
4. **`PrecisionSlider`**：
   - 替换码率原生 `range`，底槽带信号橙激活进度条、可交互滑块旋钮、`2 / 6 / 10 / 15 Mbps` 刻度线及右侧等宽数字读数胶囊。

---

## 5. 三大工作区详细布局与交互

### 5.1 开房控制台（`HostView.tsx`）
- **配置态（`!hostStatus?.running`）**：主工作区分为上层双栏滚动内容区 + 底部固定启动坞：
  - **左栏「房间与音画捕获矩阵」**：房间名称输入框、带明文显隐切换按钮的 4 位 PIN 密码框、画面采集模式分段键（`整屏 DXGI` / `单窗口 WGC`）与对应显示器/窗口 `HardwareSelect`、防回声录音策略分段键（`游戏进程树` / `全系统桌面` / `静音`）与目标进程 `HardwareSelect`。
  - **右栏「画质、码率与抗弱网」**：分辨率与帧率 3 档硬件键帽、`PrecisionSlider` 目标码率推子（2.0～15.0 Mbps）、`关键帧 XOR FEC 抗丢包` 与 `AIMD 动态码率自适应` 两个 `RockerSwitch` 说明卡片。
  - **底部固定启动坞（Sticky Launch Dock）**：左侧 `房主保留 P1` 开关；中间实时配置摘要胶囊；右侧信号橙 **`开启同乐房间`** 主动作按钮。
- **运行态（`hostStatus?.running`）**：
  - **顶部信号广播条**：`ON AIR` 脉冲指示灯 + 房间名称 + 实时 `FPS` / `Mbps` 等宽读数 + `临时静音 / 解除静音` + 红黑警戒样式 **`紧急收回全部键鼠`**（悬浮提示 `Ctrl+Alt+Shift+Backspace`）+ `关闭房间`。若 `audio_mute_reason === "ProcessExited"`，下方立即显示提示条并提供一键 `切回系统桌面音频`。
  - **双通道连接仓（等高双栏）**：
    - 左仓「直连与局域网」：显示 `UDP 端口` 与可点击复制的地址芯片列表（`[Lan]` / `[VirtualLan]` / `[PublicIpv6]` 等，点击后短暂呈现“已复制”提示）。
    - 右仓「跨网 STUN 口令打洞」：展示 `NAT_LABEL` 诊断胶囊、Step 1 `生成并复制 RM1:H` 按钮（含 `invite_token` 单行只读展示与再复制按钮）、Step 2 `RM1:G:` 输入框与翠绿 `导入打洞` 按钮。
  - **P1～P4 玩家席位机架（2×2 矩阵）**：
    - 顶部附带动态开关 `房主留用 P1`；
    - 4 个固定席位卡按 2×2 排布（`P1`～`P4` 左侧带对应席位识别色灯条）：
      - **房主本地占用**：明确提示房主本地物理手柄/键鼠使用此槽位。
      - **好友已连入**：显示昵称与连接路径徽章（`局域网直连` / `STUN P2P 打洞` 等）、三列等宽链路遥测格（`RTT` / `抖动` / `丢包`）、独立的 `键盘` / `鼠标` 机械授权按钮、`HardwareSelect` 席位迁移器（移至 P1～P4）及 `踢出` 按钮。
      - **空闲槽位**：低对比度虚线槽位占位与待机灯点。

### 5.2 加入房间终端（`GuestView.tsx`）
- **未连接态（左右双栏）**：
  - **左栏「玩家身份、外设与局域网发现」**：
    - 身份行：昵称输入框 + 带显隐切换的房间 PIN 框；
    - 输入外设模式：`SegmentedDeck` 切换「物理 XInput 手柄」与「键盘模拟虚拟 Xbox 手柄」，物理模式下展示本地手柄槽位 `HardwareSelect`（无手柄时高亮提示可切换键盘模拟）；
    - 局域网发现与直连：带脉冲扫描动画的 `扫描局域网` 按钮 + 扫描到的房间卡片列表（房名、房主名、人数占用条、PIN 锁定标识、地址，点击即加入）+ 底部 `IP:Port` 直连输入框与 `直连加入` 按钮。
  - **右栏「STUN 跨网打洞双步引导卡」**：
    - Step 1：粘贴房主 `RM1:H:` 邀请码文本框 + `解析并生成 RM1:G 回执码` 按钮；
    - 生成 `stunPrep` 后展开诊断与回执区：双方 `NAT` 兼容徽章（若 `both_symmetric_warning` 则弹出琥珀色建议条）、只读 `RM1:G:` 框、一键复制按钮以及醒目翠绿 **`房主已导入，开始打洞连接`** 主按钮。
- **已连接态**：
  - 顶部链路头：房间名称 + 匹配 P1～P4 色环的座位徽章 + 路径类型徽章 + `断开联机` 按钮；
  - 4 格硬件遥测仪表：`端到端 RTT / 抖动`、`丢包率 / 帧率`、`硬解耗时 / 房主编码器`、`输入权限灯阵（手柄 / 键盘 / 鼠标）`；
  - 底部实时操控台：`键盘模拟手柄`开关、`3D 相对鼠标锁定`开关（无鼠标权限时禁用）及物理键帽样式展示的播放窗快捷键图例（`F11 全屏`、`Ctrl+Shift+O 诊断 HUD`、`Ctrl+Alt 释放鼠标`）。

### 5.3 手柄键位映射工作台（`KeymapStudio.tsx` + `XboxControllerSvg.tsx`）
- **左侧「交互式 SVG Xbox 360 手柄总成」**：
  - 自绘高精度几何线框风格手柄矢量图，映射全部 22 个可绑定热点：`LB / RB`、`LT / RT`、左摇杆（↑↓←→ 四向）、右摇杆（↑↓←→ 四向）、十字键（↑↓←→ 四向）、`A / B / X / Y`（带 Xbox 经典四色点缀）、`Back / Start`。
  - 悬停或选中任一热区时，SVG 对应部位与右侧列表行同步高亮；进入监听态时呈现信号橙呼吸脉冲，底部操作栏提示「正在监听按键 · 请按下目标键（Esc 取消）」。
- **右侧「分组键位清单」**：
  - 按 `左摇杆` / `右摇杆` / `十字键` / `动作键 (ABXY)` / `肩键与扳机` / `系统菜单键` 六组呈现，每格清晰展示功能名与凹陷按键帽（`formatVk(keymap[key])`）；顶部工具栏提供 `恢复默认键位` 按钮。

---

## 6. 组件拆分与验证计划

### 6.1 目标文件清单
- 修改：`apps/remoaster-app/src-tauri/tauri.conf.json`
- 修改：`apps/remoaster-app/src-tauri/capabilities/default.json`
- 修改：`apps/remoaster-app/index.html`、`apps/remoaster-app/src/styles.css`、`apps/remoaster-app/src/App.tsx`
- 新增：`apps/remoaster-app/src/components/TitleBar.tsx`
- 新增：`apps/remoaster-app/src/components/ConsoleRail.tsx`
- 新增：`apps/remoaster-app/src/components/HardwareControls.tsx`
- 新增：`apps/remoaster-app/src/components/HostView.tsx`
- 新增：`apps/remoaster-app/src/components/GuestView.tsx`
- 新增：`apps/remoaster-app/src/components/XboxControllerSvg.tsx`
- 新增：`apps/remoaster-app/src/components/KeymapStudio.tsx`

### 6.2 验证与验收标准
1. `npm run build`（含 `tsc && vite build`）在 `apps/remoaster-app` 下零报错通过；
2. 检查 Rust/Tauri 构建（`cargo check` / `tauri build` 视环境快速校验 capabilities 与 `tauri.conf.json` 合法性）；
3. 启动预览（Vite dev / 浏览器实机渲染截图或 Tauri 运行验证），检查 `1120×760` 与 `900×640` 窗口尺寸下无边框标题栏拖曳/三键、所有自定义下拉/拨片/滑块交互、Host 配置态/运行态、Guest 未连/已连态、以及 Keymap SVG 交互高亮与绑定状态均正常且无溢出错位。
