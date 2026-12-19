<div align="center">
  <img src="apps/remoaster-app/src/assets/logo.png" alt="Remoaster Logo" width="112" height="112" />
  <h1>Remoaster</h1>
  <p><strong>零服务端 · 混合 GPU 硬编硬解 · 超低延迟 P2P 本地同乐远程联机软件</strong></p>
  <p>面向双端 Windows 的开源本地同乐平替方案（1 名房主 + 最多 3 名好友，共 1～4 人同屏联机）</p>
</div>

---

## 核心特性

- **免装驱动跨省/热点一键联机与端到端加密**
  - 支持 **局域网 UDP 广播自动发现**（默认发现端口 `47890`）、**IPv4 / IPv6 / 虚拟局域网直连**（默认端口 `47891`）。
  - 房主开房后自动生成 **房间口令 (`RM1:H:`)**，好友粘贴点击 **「一键加入房间」** 即可：优先走局域网/IPv6/直连，遇到手机热点或双对称型 NAT 限制时自动无感启动内置 **EasyTier 无驱动用户态备用通道（`--no-tun`，无需安装虚拟网卡或管理员权限）**，并自动切换省流保护档位。设置页支持填写自定义 EasyTier 节点；高级折叠区仍保留纯 P2P `RM1:G:` 回执码打洞模式。
  - 全链路采用 **`Noise_XX`（Curve25519 + ChaCha20-Poly1305 + BLAKE2s）** 端到端加密（备用通道仅转发密文），并支持 4 位房间 PIN 码 PSK 校验。
- **混合显卡零拷贝硬件管线**
  - 房主端支持 **DXGI Desktop Duplication 整屏采集** 与 **Windows.Graphics.Capture (WGC) 单游戏窗口采集**（防止切屏隐私泄露）。
  - 通过 **Media Foundation** 自动适配 **NVIDIA NVENC / AMD AMF / Intel QSV**（D3D11 零拷贝直通 -> CPU Staging 硬编 -> Windows 内置软件 H.264 MFT 兜底），支持 `720p30` / `720p60` / `720p120` / `1080p60` 与单编码多路扇出。
  - 好友端采用独立 **原生 Win32 + D3D11 `FLIP_DISCARD`** 零积压渲染窗，支持硬件解码与可折叠诊断 HUD。
- **防开黑回声进程级音频**
  - 基于 **WASAPI + Opus 10ms** 低延迟音频流，在 Windows 10 2004+ / Windows 11 上支持 **按进程树抓取游戏声音**，彻底隔离 KOOK / Discord / YY / QQ 语音回声；目标游戏退出时自动静音防泄露。
- **弱网 4 车道优先级调度与抗丢包**
  - 严格抢占式发送车道（控制信令/震动 -> 手柄键鼠输入 -> 10ms 音频 -> 码率感知微步调视频分片），配合 **关键帧与 P 帧动态 XOR FEC**、**Opus 冗余/PLC 音频补帧** 与 **实测丢包驱动的 AIMD 动态码率自适应**。
- **P1～P4 虚拟手柄与三道安全护栏**
  - 房主端通过 **ViGEmBus** 虚拟 Xbox 360 手柄并支持马达震动回传，掉线 60 秒内自动保留席位。
  - 无手柄好友支持 **键盘模拟虚拟 Xbox 手柄**（内置交互式手柄图示改键与热更新保存）。
  - 默认仅开放手柄权限，房主可按好友独立开关键盘/鼠标权限；内置危险组合键拦截（`Alt+F4`、`Win+L` 等）、全局紧急收回热键与失焦/断线 **Zero-Out 自动归零**。
- **桌面原生交互界面**
  - 无边框 Tauri 2 桌面控制台，支持 **跟随系统 / 夜间模式 / 白天模式** 三态主题，以及 **默认纯色 / 柔和渐变 / 本地自定义图片背景**（模糊度与遮罩浓度实时可调）。

---

## 常用快捷键

| 场景 | 快捷键 | 作用 |
| :--- | :--- | :--- |
| **房主端全局** | `Ctrl + Alt + Shift + Backspace` | 紧急收回全部好友键鼠权限并归零 |
| **好友播放窗** | `F11` | 切换全屏 / 无边框窗口 |
| **好友播放窗** | `Ctrl + Shift + O` | 显示 / 隐藏角落链路与解码诊断 HUD |
| **好友播放窗** | `Ctrl + Alt` | 释放 3D 视角相对鼠标锁定 |

---

## 项目结构

| 目录 | 职责说明 |
| :--- | :--- |
| `crates/remoaster-proto` | 二进制传输帧格式、视频 MTU 分片重组与 XOR FEC、`RM1:` 连接口令编解码 |
| `crates/remoaster-net` | 单 Socket 多路复用、LAN 发现、STUN 与 NAT 诊断、`Noise_XX` 加密、4 车道调度与 AIMD |
| `crates/remoaster-media` | DXGI / WGC 抓屏、D3D11 NV12 缩放、MF 混合显卡硬编硬解、WASAPI 进程音频与原生播放窗 |
| `crates/remoaster-input` | ViGEmBus P1～P4 管理、XInput 轮询、键盘模拟手柄、可控 `SendInput` 与安全护栏 |
| `crates/remoaster-session` | 房间与会话状态机、单编多路扇出、席位保留与遥测聚合 |
| `apps/remoaster-app` | Tauri 2 + React 19 + TypeScript 桌面端控制面板与打包配置 |

---

## 运行与开发要求

- **操作系统**：Windows 10 / 11（64 位）
- **房主端运行依赖**：需安装开源虚拟手柄驱动 [ViGEmBus](https://github.com/nefarius/ViGEmBus/releases)（应用顶部会在未检测到驱动时提供下载引导）
- **本地开发构建依赖**：
  - [Rust](https://www.rust-lang.org/) 工具链（Workspace 使用 `edition = "2024"`）
  - [Node.js](https://nodejs.org/)（18+ / npm）
  - CMake（用于编译 `opus1` 原生依赖）
  - Windows WebView2 Runtime（Windows 11 默认内置）

### 从源码运行或打包

```powershell
# 1. 拉取内置无驱动备用通道组件（EasyTier v2.6.4，LGPL-3.0）
.\scripts\fetch-easytier.ps1

# 2. 安装前端依赖
cd apps/remoaster-app
npm install

# 3. 启动 Tauri 桌面端开发模式
npm run tauri dev

# 4. 构建 Windows 安装包（产物位于 target/release/bundle/nsis/）
npm run tauri build
```

### 运行单元测试

```powershell
cargo test --workspace
```

---

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。安装包中可选内置的独立无驱动备用通道子进程组件 [EasyTier](https://github.com/EasyTier/EasyTier) 基于 **LGPL-3.0** 协议分发，详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
