# Remoaster 实施计划（Implementation Plan）

- **依据规格**：[2026-12-18-remoaster-design.md](file:///e:/remoaster/docs/superpowers/specs/2026-12-18-remoaster-design.md)
- **目标交付物**：完整可编译、可测试、可打包运行的双端 Windows 桌面软件成品（包含 Phase 1 核心闭环、Phase 2 零服务端 STUN 口令打洞 / 进程音频防回声 / 单窗口采集 / 键盘映射手柄 / 可控键鼠安全护栏，以及 Phase 3 关键帧 FEC / AIMD 自适应码率 / 窗口诊断 HUD）。
- **构建环境基线**：`rustc 1.99.1 (x86_64-pc-windows-msvc)`、`node`、`@tauri-apps/cli 2.13.1`、`cmake.exe`（位于 `D:\C++\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin`）、已安装 `ViGEmBus.sys`、GPU `NVIDIA GeForce RTX 4060 Laptop GPU` + Windows 11 Build 26300。

---

## 阶段拆解与任务清单

### Task 1：初始化 Cargo Workspace 与 `remoaster-proto` 纯协议层
- **目标文件**：
  - `Cargo.toml`（Workspace 根配置，统一版本与依赖）
  - `crates/remoaster-proto/Cargo.toml`
  - `crates/remoaster-proto/src/lib.rs`、`packet.rs`、`fragment.rs`、`token.rs`、`telemetry.rs`
- **功能实现**：
  - 定义 `0x80..0xFF` 首字节协议帧（与 RFC 5389 STUN `0x00..0x03` 隔离），覆盖控制信令、视频分片、IDR XOR FEC、Opus 音频、手柄/键盘/鼠标输入、震动回传、PLI 请求、心跳与遥测报告。
  - 实现视频帧 MTU (`<= 1200B`) 分片器与无阻塞乱序重组器（含单分片丢失时的 XOR FEC 恢复）。
  - 实现紧凑 `RM1:H:<base64url>` / `RM1:G:<base64url>` 连接口令编解码与 CRC32 校验。
- **验证标准**：`cargo test -p remoaster-proto` 全量单元测试通过（包编解码、分片边界、FEC 恢复、畸形输入拒绝）。

### Task 2：实现 `remoaster-net` 零服务端 P2P 网络与优先级传输层
- **目标文件**：
  - `crates/remoaster-net/Cargo.toml`
  - `crates/remoaster-net/src/lib.rs`、`stun.rs`、`discovery.rs`、`crypto.rs`、`scheduler.rs`、`aimd.rs`、`transport.rs`
- **功能实现**：
  - 单端口双栈 UDP Socket 复用与 LAN UDP 广播发现（`47890` 默认发现端口，`47891` 默认直连端口）。
  - RFC 5389 STUN 异步并发探针（可配置服务器池，400ms 期限，Cone vs Symmetric NAT 诊断，离线时优雅降级不阻断 LAN/IPv6）。
  - `Noise_XX_25519_ChaChaPoly_BLAKE2s`（`snow`）端到端加密：明文前置 `Hello` 协商 `auth_mode (None | PinPsk)`，PIN 错误明确返回 `AuthRejected`；STUN 模式校验远程口令公钥一致性。
  - 多候选（LAN / 虚拟网卡 / IPv6 / STUN IPv4）并发打洞竞速选优。
  - 4 车道严格抢占发包调度器（Lane 0 控制/PLI/震动 -> Lane 1 输入带前帧状态冗余 -> Lane 2 10ms 音频 -> Lane 3 2～3ms 微步调视频分片）+ AIMD 自适应码率控制器。
- **验证标准**：`cargo test -p remoaster-net` 通过 STUN 报文编解码、`Noise_XX` 加密与 PIN 拒绝、本机 loopback 丢包模拟与优先级抢占/FEC 恢复测试。

### Task 3：实现 `remoaster-media` 音视频采集、混合显卡硬编硬解与原生 D3D11 播放窗
- **目标文件**：
  - `crates/remoaster-media/Cargo.toml`
  - `crates/remoaster-media/src/lib.rs`、`d3d.rs`、`capture_dxgi.rs`、`capture_wgc.rs`、`mf_codec.rs`、`audio.rs`、`player_window.rs`
- **功能实现**：
  - 枚举 DXGI 适配器（优先匹配目标输出 LUID，规避纯虚拟显示适配器的无编码器陷阱），构建 `ID3D11Device` + `ID3D11VideoProcessor`（等比缩放与黑边计算 `ContentViewport` + BGRA <-> NV12）。
  - DXGI Desktop Duplication（`DXGI_ERROR_ACCESS_LOST` 自动重建 + 静态帧跳过）与 WGC 单窗口采集（支持枚举可捕获窗口）。
  - Media Foundation H.264 硬件编码器自检降级链（`D3D11 零拷贝硬编 MFT` -> `CPU Staging 硬编 MFT` -> `Windows 内置软件 H.264 MFT`），支持 0 B 帧低延迟 CBR、`ForceKeyFrame` 按需 IDR、动态码率更新与硬件解码器。
  - 音频：Opus 48kHz 立体声 10ms 编码/解码；Host 支持 WASAPI 系统环回及 Windows 10 2004+/11 进程树防回声环回（`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`，目标进程退出自动静音）；Guest 支持 WASAPI 低延迟输出（10～20ms 目标缓冲，>40ms 追帧丢弃）。
  - 原生 Win32 + D3D11 `FLIP_DISCARD` 播放窗口：支持 `F11` 全屏、角落可折叠诊断 HUD（`Ctrl+Shift+O`）、`Ctrl+Alt` 释放相对鼠标锁定，并向上抛出聚焦状态与键鼠/窗口事件。
- **验证标准**：`cargo test -p remoaster-media` 通过编解码自环冒烟测试（D3D11 测试帧 -> 真实 MF 编码 -> 真实 MF 解码 -> 非空/色彩校验）与音频重采样/Opus 闭环测试。

### Task 4：实现 `remoaster-input` 虚拟手柄、键盘映射与安全护栏
- **目标文件**：
  - `crates/remoaster-input/Cargo.toml`
  - `crates/remoaster-input/src/lib.rs`、`vigem.rs`、`seat.rs`、`keymap.rs`、`kbm_guard.rs`、`guest_xinput.rs`
- **功能实现**：
  - ViGEmBus 驱动检测 + P1～P4 虚拟 Xbox 360 控制器管理、马达震动回调与 60 秒断线座位保留策略。
  - Guest XInput 手柄状态轮询（变化驱动 + 20Hz 保活 + 震动执行）与可配置 JSON 键盘转手柄映射器（斜向摇杆圆盘归一化）。
  - 可控 `SendInput` 键鼠注入：`ContentViewport` 归一化坐标还原、`WM_INPUT` 相对鼠标增量、危险系统快捷键拦截（`Alt+F4` / `Win+L` / `Win+R` / `Ctrl+Shift+Esc`）、全局紧急收回热键（`Ctrl+Alt+Shift+Backspace`）、以及强保证的 `Zero-Out Invariant`（断线/失焦/撤权立即释放所有已按按键与归零摇杆）。
- **验证标准**：`cargo test -p remoaster-input` 通过键盘映射、安全黑名单与归零不变量单测，以及本机真实 ViGEmBus 挂载/按键/归零/卸载集成测试。

### Task 5：实现 `remoaster-session` 编排层与端到端联机自检
- **目标文件**：
  - `crates/remoaster-session/Cargo.toml`
  - `crates/remoaster-session/src/lib.rs`、`host.rs`、`guest.rs`、`types.rs`
- **功能实现**：
  - `HostSession`：管理最多 3 名好友并发连接、单路编码扇出、座位与键鼠权限下发、PLI 250ms 节流、遥测聚合。
  - `GuestSession`：封装直连/LAN/STUN `RM1:` 加入流程、启动并绑定原生 D3D11 播放窗、路由输入采集与媒体播放。
  - `SessionManager`：统一命令/事件流接口 + 自带无界面联机测试工具（或集成测试验证 Host <-> Guest 本机加密推流与虚拟手柄输入闭环）。
- **验证标准**：`cargo test -p remoaster-session` 通过本机 Host <-> Guest 会话握手、视频/音频帧转发、座位分配、权限拦截与断线归零集成测试。

### Task 6：构建 `remoaster-app` Tauri 2 桌面客户端与安装包
- **目标文件**：
  - `apps/remoaster-app/package.json`、`src/`（React + TypeScript + Vite 前端）、`src-tauri/`（Tauri 2 Rust 后端、图标、权限配置）
- **功能实现**：
  - 房主控制台（采集源/进程防回声选择器、画质/PIN 配置、直连信息 + `RM1:` 邀请码/回执码交换与剪贴板识别、P1～P4 座位权限面板、实时 RTT/丢包/路径/编码器状态）。
  - 好友控制台（LAN 房间自动扫描、IP 直连、`RM1:` 粘贴与回执生成、键盘映射虚拟手柄可视化配置器）。
  - 顶部 ViGEmBus 驱动检测徽章（含安装引导弹窗）与本机 GPU 编码能力自检状态。
- **验证标准**：前端 `npm run build` 无报错，`cargo check` / `tauri build` 成功产出可执行 `remoaster-app.exe` 与安装器（或便携版可执行文件）。

### Task 7：全量回归自查与成品交付
- 逐 crate 运行全量测试与 Clippy 检查，实测启动构建出的可执行程序验证界面渲染与核心服务初始化无崩溃，核对规格书无遗漏项后提交干净的 Git 历史。
