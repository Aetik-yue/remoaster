# Remoaster 系统设计规格说明书（Design Spec）

- **日期**：2026-12-18
- **项目定位**：面向双端 Windows 的超低延迟、零服务端 P2P 本地同乐远程联机软件（Steam Remote Play Together 平替）
- **核心设计目标**：极低端到端延迟、N/A/I 混合显卡稳定硬编硬解、零自建后端（直连 + 公共 STUN 口令打洞）、多虚拟手柄槽位管理、防开黑语音回声

---

## 1. 目标与边界

### 1.1 目标用户与使用场景
- **运行平台**：双端原生 Windows 10/11（64 位）桌面客户端（房主端 Host 与好友端 Guest）。
- **联机规模**：1 名房主 + 最多 3 名好友（共 1～4 人本地同屏游戏）。
- **网络条件**：无自建公网信令/中继服务器，支持局域网自动发现、IPv4/IPv6/虚拟局域网直连，以及跨网 NAT 下通过公共 STUN 交换紧凑口令进行 UDP 打洞。
- **画质与硬件**：默认 **1280×720 @ 60 fps**（可选 720p120 / 1080p60），适配 **NVIDIA NVENC / AMD AMF / Intel QSV** 混合显卡环境，并提供软件兜底。
- **音频策略**：不做内置语音连麦，专注通过 Windows 进程级音频捕获隔离第三方语音软件（KOOK / Discord / YY / QQ），从根源消除回声。

### 1.2 明确的非目标（Out of Scope for v1）
- 不支持 macOS / Linux / 浏览器端 / 移动端。
- 不内置 VoIP 语音通话、麦克风采集与回声消除（AEC）。
- 不搭建公网中心化 TURN 中继或账号体系。
- 不提供远程桌面文件传输、剪贴板双向同步、多显示器远程办公切换等 Parsec 式全能远程协助功能。

---

## 2. 总体架构与模块边界

采用 **Cargo Workspace + Tauri 2** 分层设计，将底层媒体/网络/输入与桌面外壳解耦，确保所有核心 Crate 可独立编译与单元测试。

```text
+-------------------------------------------------------------------+
|                   remoaster-app (Tauri 2 + React TS)              |
|   房间向导 / 连接码交换 / ViGEm 引导 / P1-P4 座位台 / 遥测仪表盘    |
+---------------------------------+---------------------------------+
                                  | 异步命令通道 & 状态事件流
                                  v
+-------------------------------------------------------------------+
|                  remoaster-session (会话状态机与编排)              |
|      HostSession (单次编码多路扇出)  |  GuestSession (窗口与输入)    |
+-----------+-----------------------+-----------------------+-------+
            |                       |                       |
            v                       v                       v
+-------------------+   +-------------------+   +-------------------+
|   remoaster-net   |   |  remoaster-media  |   |  remoaster-input  |
|  单Socket UDP复用  |   | DXGI/WGC 抓屏      |   | ViGEm P1-P4 虚拟  |
|  STUN + IPv6竞速   |   | D3D11 缩放/NV12    |   | 键盘映射虚拟手柄   |
|  Noise_XX 加密     |   | MF 硬编/硬解       |   | 受控 SendInput     |
|  4车道防阻塞队列    |   | WASAPI 进程音频    |   | 紧急收回 & 归零     |
+---------+---------+   | 原生 D3D11 播放窗   |   +---------+---------+
          |             +---------+---------+             |
          +-----------------------+-----------------------+
                                  |
                                  v
                +-----------------------------------+
                |  remoaster-proto (纯 Rust 协议层)  |
                | 二进制帧头 / 分片 / 口令 / 遥测结构 |
                +-----------------------------------+
```

### 各 Crate 单一职责定义

| Crate | 职责 | 对外接口边界 | 关键外部/系统依赖 |
| :--- | :--- | :--- | :--- |
| `remoaster-proto` | 线缆二进制协议编解码、视频分片重组数据结构、紧凑连接口令（`RM1:`）编解码、遥测与控制消息定义 | 纯内存结构体与无状态编解码函数，零 OS 与 I/O 依赖 | 无系统依赖 |
| `remoaster-net` | 单 UDP Socket 多路复用、LAN 广播发现、RFC 5389 STUN 探测与 NAT 诊断、多候选并发打洞、`Noise_XX` 加密、4 车道优先级调度与微步调发包 | `HostTransport` / `GuestTransport` 异步通道（发送帧与输入、接收事件与链路遥测） | `tokio`, `snow` (Noise), WinSock UDP |
| `remoaster-media` | 抓屏（DXGI / WGC）、GPU 缩放与 NV12 转换、MF 硬件编码（N/A/I 自检）与系统软件 MFT 兜底、WASAPI 音频抓取（系统/进程树）、Opus 编解码、Guest 硬件解码与原生 Win32+D3D11 渲染窗口 | `MediaHostPipeline`（输出编码帧与音频包，接受 `force_idr` / `set_bitrate`）、`MediaGuestPlayer`（接收网络帧并渲染） | `windows-rs` (D3D11, DXGI, MF, WASAPI, WGC), Opus |
| `remoaster-input` | Guest 本地手柄轮询、键盘转虚拟手柄映射器、Host ViGEmBus P1～P4 虚拟 Xbox 360 手柄管理、震动回传、可控键鼠注入与安全护栏 | `InputCollector` (Guest) 与 `InputInjector` (Host)，提供显式 `zero_all(seat)` 与 `revoke_kbm()` | `vigem-client`, `windows-rs` (XInput, SendInput, RawInput) |
| `remoaster-session` | 协调登录/房间生命周期、玩家座位表与重连保留、单路编码向最多 3 名好友扇出、权限校验、遥测聚合 | `SessionManager` 暴露强类型 `Command` 与 `Event` 流给桌面 UI | 组合以上 4 个 Crate |
| `remoaster-app` | Tauri 2（WebView2）主控面板、React + TypeScript 界面、ViGEmBus 安装检测引导、全局紧急热键监听、配置持久化 | 调用 `remoaster-session` 命令并渲染遥测视图；拉起/管理独立原生播放窗口 | Tauri 2, Vite, React, TypeScript |

---

## 3. 音视频与原生渲染管线（`remoaster-media`）

### 3.1 房主端视频管线（Zero-Copy GPU 优先）
1. **视频采集模式**：
   - **主模式（Phase 1 起）**：`IDXGIOutputDuplication`（DXGI Desktop Duplication）在拥有桌面输出权（匹配 Adapter LUID）的 `ID3D11Device` 上采集桌面纹理 `ID3D11Texture2D`（BGRA），避免笔记本“核显显示 + 独显渲染”跨 PCIe 往返拷贝。采用事件/定时混合驱动：画面静止时不强制重复编码；遇到 UAC 或全屏切换返回 `DXGI_ERROR_ACCESS_LOST` 时，50ms 内自动重建采集会话。
   - **单窗口模式（Phase 2）**：`Windows.Graphics.Capture`（WGC）仅捕获目标游戏窗口，房主切换至聊天/浏览器窗口时暂停或输出保护画面以防隐私泄露。
2. **GPU 缩放与色彩空间转换**：
   - 使用同一 `ID3D11Device` 上的 `ID3D11VideoProcessor`（并记录有效内容矩形 `ContentViewport`，按宿主宽高比等比缩放至目标框内加黑边，不拉伸变形）完成 BGRA -> `NV12` 转换及缩放到目标分辨率（默认 `1280×720`）。
3. **混合显卡硬件编码与启动自检降级链**：
   - 统一编码规格：**H.264 Annex-B（Main/High Profile，NV12，0 B 帧，`CODECAPI_AVLowLatencyMode = TRUE`，长 GOP 300 帧 + 按需 IDR）**。
   - 码率控制：低延迟 CBR / 受限 VBR，预设档位：`720p60`（默认 6 Mbps，可调 2～15 Mbps）、`720p120`（10 Mbps）、`1080p60`（12 Mbps）。Phase 3 在双方协商支持时可选开启 HEVC。
   - **编码器探测与降级链**：启动房间前执行 1 帧空转探测，记录实际命中后端供 UI 显示：
     1. 硬件 MFT + D3D11 纹理零拷贝直通（覆盖 NVIDIA NVENC / AMD AMF / Intel QSV）；
     2. 硬件 MFT + CPU Staging NV12 拷贝回退（兼容部分拒绝 D3D11 MFT Surface 的老显卡驱动）；
     3. Windows 内置 Media Foundation 软件 H.264 MFT（`MFT_ENUM_FLAG_SYNCMFT`）作为最终兜底，保持全编码链均统一在 MF 接口内且无额外原生视频库编译依赖。
4. **单编码多路扇出**：无论连入 1 名还是 3 名好友，房主仅运行 **1 个编码器实例**，编码产出的 NALU 分片后广播扇出到全部已连接好友会话。

### 3.2 房主端防回声游戏音频管线
- **采样参数**：统一重采样为 **48,000 Hz、立体声、f32**，经 Opus（`OPUS_APPLICATION_RESTRICTED_LOWDELAY`，**10ms 帧长**，96 kbps）编码。
- **采集模式**：
  - **Phase 1 起步**：标准 WASAPI System Loopback（`eRender` 默认播放设备）。
  - **Phase 2 防回声主模式**：在 Windows 10 Build 19041+ / Windows 11 上，通过 `ActivateAudioInterfaceAsync` 打开 `VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`，配置 `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` 仅抓取选定游戏进程及其子进程树的音频，彻底隔离 Discord / KOOK / YY / QQ 语音。若运行在不支持进程环回的旧系统，建房前即明确提示并回退到系统环回；若运行中途目标游戏进程退出，**自动静音音频流**（绝不自动切回系统环回以免突然泄露语音回声）并通知 UI 重新绑定进程。

### 3.3 好友端零积压解码与原生渲染
- **视频解码**：优先调用支持 `MF_SA_D3D11_AWARE` 的 Media Foundation 硬件 H.264 解码器直接输出 GPU `NV12` 纹理（失败回退软件解码）。
- **零积压原则**：收到完整视频帧即刻送解；解码输出后**不排队**，若渲染线程发现已有更新帧到达，直接丢弃旧帧并用 `ID3D11VideoProcessor` 写入独立原生 Win32 窗口的 `DXGI_SWAP_EFFECT_FLIP_DISCARD` SwapChain（支持 `DXGI_PRESENT_ALLOW_TEARING` 低延迟模式）。
- **音频播放**：WASAPI 低延迟输出配合自适应微缓冲（目标水位 **10～20ms**），若因网络卡顿导致缓冲堆积超过 **40ms**，主动丢弃最旧样本追帧至 15ms，避免音画延迟持续累积。

---

## 4. 零服务端 P2P 网络与传输协议（`remoaster-proto` & `remoaster-net`）

### 4.1 协议分层与单 Socket 多路复用
同一绑定端口的 UDP Socket（及可选并发 IPv6 Socket）通过首字节区分协议族，保证 STUN 探针、NAT 打洞与加密媒体流**共用同一个 NAT 映射端口**：
- 首字节 `0x00..0x03`：RFC 5389 STUN 探测报文 / 响应；
- 首字节 `0x80..0xFF`：`remoaster-proto` 加密会话包（Noise 握手帧或 ChaCha20-Poly1305 数据帧）。

### 4.2 双模式零服务端连接与穿透策略
1. **直连 / 局域网发现模式（Phase 1）**：
   - 局域网通过受限 UDP 广播（默认发现端口 `47890`，支持自定义，广播房间名、监听端口、`requires_pin` 标志与房主公钥指纹）自动发现房间；
   - 或直接输入房主展示的 `IP:Port`（默认服务端口 `47891`，占用时自动顺延；支持局域网 IPv4、公网 IPv4、IPv6、Tailscale/ZeroTier 虚拟网卡 IP）+ 可选 4 位房间 PIN 码直接连接，无需回执码。
2. **公共 STUN 口令打洞模式（Phase 2）**：
   - **邀请码生成（房主）**：并发向可配置的公共 STUN 服务器池（默认配置 `stun.miwifi.com:3478`、`stun.qq.com:3478`、`stun.cloudflare.com:3478`，总探测超时 400ms；全部不可达时不阻塞局域网/IPv6 候选收集）发包，获取外网反射地址并完成 **NAT 类型诊断**（对比两个 STUN 端口判定 Cone NAT 与 Symmetric NAT）。将 `版本号 + 房主临时公钥 + 房间盐值 + 座位预留标识 + 本地/虚拟网卡/IPv6/STUN候选地址列表` 压缩编码为紧凑前缀口令 **`RM1:H:<base64url>`**（约 150～220 字符）。
   - **回执码交换（好友）**：好友粘贴 `RM1:H:...`，本地完成相同候选探测并生成 **`RM1:G:<base64url>`** 返回房主（Tauri 窗口切回聚焦时支持一键识别剪贴板 `RM1:` 前缀口令）。
   - **并发路径竞速**：双方同时向对方的全部有效候选（LAN / 虚拟局域网 / IPv6 直连 / STUN 反射 IPv4）发送绑定加密握手探测，取最先完成加密确认且 RTT 最低的通路作为主链路。
   - **NAT 失败诚实提示**：若探测出双端均为 IPv4 对称型 NAT 且均无有效 IPv6，在尝试打洞前即提示“当前双端网络环境难以直接穿透，建议由另一端做房主、开启 IPv6 或启用虚拟局域网”。

### 4.3 端到端加密
- 统一采用 **`Noise_XX`（Curve25519 + ChaCha20-Poly1305 + BLAKE2s）** 建立加密通道。握手前置明文帧头部携带 `auth_mode`（`None` 或 `PinPsk`），在开启 PIN 时将 4 位房间密码通过标准 Noise PSK 混入握手，同时在口令错误/未提供 PIN 时返回明确 `AuthRejected` 提示而非静默超时；STUN 口令模式额外校验证明对方持有口令中声明的公钥，防中间人注入。

### 4.4 4 车道优先级调度与抗弱网机制
- **发送车道（严格抢占）**：
  - **Lane 0（最高）**：Ping/Pong 心跳、会话控制信令、座位与键鼠权限变更、PLI 关键帧请求、震动反馈。
  - **Lane 1（紧随）**：**手柄/键鼠输入包**（每包携带单调序号与前 1 帧状态摘要冗余，单包丢失不丢按键，永远插队发出）。
  - **Lane 2**：**10ms Opus 音频包**。
  - **Lane 3（可让路）**：**MTU ≤ 1200 字节的视频分片**。当单帧拆分超过 4 个分片（如 IDR 关键帧）时，采用 **2～3ms 微步调发送（Micro-pacing）**，防止突发打满家用光猫/路由器缓存导致操作延迟暴涨（Bufferbloat）。
- **无阻塞恢复策略**：
  - 普通 P 帧丢片不阻塞后续帧与输入流；当发现连续丢帧或关键参考帧残缺时，Guest 立即发送 **PLI**，Host 节流（最短间隔 ≥ 250ms）触发单个 IDR 帧恢复。
  - **Phase 3 抗弱网增强**：为 IDR 帧与音频包增加轻量 XOR FEC 冗余，并基于 RTT 突增与丢包率实现动态码率 AIMD 平滑降升（2 Mbps ～ 设定上限）。

---

## 5. 虚拟手柄、可控键鼠与安全护栏（`remoaster-input` & `remoaster-session`）

### 5.1 ViGEmBus 座位表与重连保留
- **驱动检查**：房主进入房主页面时探测 `ViGEmBus` 是否可用；缺失时给出明确一键安装/下载指引（不阻塞纯推流查看画面）。
- **座位映射策略（P1～P4）**：
  - 房主界面展示 4 个显式座位（Seat 1～4）。默认规则：若房主本人使用本地物理手柄或键鼠游玩，房主占用本地 P1，连入好友按顺序挂载到虚拟控制器 `P2`、`P3`、`P4`；若房主选择将 P1 让给好友（自己仅观战或后台看房间），则从第一个空虚拟槽位起顺序分配。
  - **物理手柄顺序说明**：Windows XInput 按控制器接入顺序分配索引，系统无法在不隐藏本地手柄的前提下抢占已插拔物理手柄的 0 号索引；UI 对此做直观提示（房主本地有物理手柄时该手柄恒为 P1，虚拟好友自然占 P2～P4）。
  - **断线座位保留**：房主记忆各好友会话公钥对应的座位，若好友意外掉线并在同房间 60 秒内重连，优先恢复至原座位并重新挂载对应虚拟手柄（房主也可手动点击释放或踢出）。
- **震动回传**：ViGEmBus 收到游戏马达震动事件后，经 Lane 0 转发给对应座位的 Guest，驱动其本地物理手柄震动（键盘映射模式下静默忽略）。

### 5.2 Guest 输入采集与键盘映射（Phase 2）
- **真手柄模式**：通过 XInput / HID 以最高 250～500Hz 轮询状态，仅在按键/摇杆变化或 20Hz 低频保活时发包。
- **键盘转虚拟 Xbox 手柄**：无手柄好友可在 Guest 端开启键盘映射（内置默认布局如 `WASD` 左摇杆、`IJKL` 右摇杆、`Space/J/K/U/O` 对应 `A/B/X/Y` 等，支持自定义保存 JSON 预设）。仅当原生播放窗口获得焦点时截获映射键位。

### 5.3 按人可控键鼠权限与三道安全护栏（Phase 2）
- **默认权限**：所有新入房好友默认 `GamepadOnly`（键盘 `false`、鼠标 `false`），房主可按好友独立开关。
- **坐标映射**：绝对鼠标发送归一化坐标 `(0.0..1.0, 0.0..1.0)`，Host 端按 `ContentViewport` 还原到游戏实际画面区域（自动扣除 720p 黑边偏移）；3D 视角游戏支持 Guest 在播放窗口开启相对鼠标锁定（`ClipCursor` + `WM_INPUT` 增量，统一使用 `Ctrl+Alt` 快捷键解锁释放光标）。
- **三道安全护栏**：
  1. **系统级危险组合键黑名单**：Host 注入前强制拦截来自远程好友的 `Alt+F4`、`Win+L`、`Win+R`、`Ctrl+Shift+Esc`、`Ctrl+Alt+Del`。
  2. **房主全局紧急收回热键**：注册全局快捷键（默认 `Ctrl+Alt+Shift+Backspace`），按下即刻关闭所有好友键鼠权限并执行一次全局按键释放。
  3. **自动归零不变量（Zero-Out Invariant）**：任一好友失去窗口焦点、被关闭权限、被踢出或心跳超时（> 5s），Host 立即对该好友名下按住的所有虚拟键盘键触发 `KEYEVENTF_KEYUP` 并将虚拟手柄全部摇杆/扳机/按键清零后释放。

---

## 6. 客户端交互与遥测界面（`remoaster-app`）

1. **主控面板（Tauri 2 + React + TypeScript）**：
   - 首页选择「创建房间（房主）」或「加入房间（好友）」，顶部展示 ViGEmBus 状态及本机显卡硬件编码探测结果。
   - 房主控制台：采集源选择器（显示器 / Phase 2 游戏窗口 + 进程音频隔离目标）、画质预设、直连信息 + STUN `RM1:` 邀请码/回执码交换区、P1～P4 座位表（延迟 RTT、丢包率、当前路径 `LAN / IPv6 / STUN`、键鼠权限开关、踢出按钮）。
   - 好友控制台：局域网自动扫描列表、IP 直连输入框、`RM1:` 邀请码粘贴与自动生成回执码面板、键盘映射方案配置页。
2. **独立播放窗口（原生 Win32 + D3D11，Phase 1 实现基础窗口，Phase 3 补齐可折叠诊断 HUD）**：
   - 无浏览器合成层开销，Phase 1 即支持 `F11` 全屏 / 无边框切换及窗口标题栏基础 RTT/FPS 展示；
   - Phase 3 补充可折叠角落 HUD（`Ctrl+Shift+O`）：显示 `RTT / 抖动 / 丢包率 / 路径类型 / 编码器与解码耗时 / 座位号`。

---

## 7. 错误处理与自动化验证策略

### 7.1 典型故障恢复矩阵
| 故障场景 | 预期恢复行为 |
| :--- | :--- |
| 抓屏触发 `DXGI_ERROR_ACCESS_LOST` | 50ms 内重建 `IDXGIOutputDuplication`，保持网络连接不断开 |
| 选定显卡硬件 MFT 初始化失败 | 按“D3D11 零拷贝 -> CPU 送入硬编 -> Windows 内置软件 H.264 MFT”降级并标注当前后端 |
| 进程音频捕获目标进程已退出 | 视频推流继续，自动静音音频流（防切回桌面泄露语音回声），UI 提示重新选择进程或手动切换系统环回 |
| 公共 STUN 全部超时（如离线局域网） | 400ms 超时后正常生成仅含 LAN/IPv6 候选的连接信息，不阻断局域网联机 |
| 好友网络中断超过 5 秒 | 执行 Zero-Out 归零全部输入，保留座位 60 秒等待重连，超时后释放座位 |

### 7.2 自动化测试与验证策略
1. **`remoaster-proto` 单元测试**：分片边界、乱序重组、超时丢弃、`RM1:` 邀请码编码/损坏校验、遥测包序列化（全纯 Rust，无系统依赖）。
2. **`remoaster-input` 不变量测试**：键盘->手柄映射组合与斜向摇杆归一化、断线/撤权时所有已按按键与摇杆归零的强制不变量验证。
3. **`remoaster-net` 本地网络故障仿真测试**：在 loopback UDP 上注入随机丢包、乱序、人工延迟与突发大帧，验证 Lane 1 输入包插队抢占、微步调发送效果及 PLI 触发恢复。
4. **`remoaster-media` 单机自环冒烟测试**：程序生成 D3D11 彩色动态测试图案 -> 经真实显卡 MF 硬编 -> 送入解码器 -> 校验解码成功与画面特征值，支持在单台开发机上直接回归测试 N/A/I 显卡编码链。

---

## 8. 分阶段实施路线（供后续制定实现计划使用）

为确保每次交付都是可运行、可联机、可验收的端到端垂直切片，整体工程按以下 3 个子阶段拆解（**下一阶段首个 Implementation Plan 将聚焦 Phase 1**）：

- **Phase 1 — 局域网/直连同乐核心闭环（MVP）**：
  - 完成 Workspace 骨架与 `remoaster-proto` 核心协议；
  - `remoaster-net` 实现局域网自动发现 + IPv4/IPv6 直连 + `Noise_XX` 加密 + 4 车道调度（不含 STUN 穿透与 FEC）；
  - `remoaster-media` 实现 DXGI 整屏抓屏 + GPU 缩放到 720p60 + MF 硬编（含 N/A/I 探测与内置软件 MFT 兜底）+ WASAPI 系统环回 Opus 10ms 音频 + 原生 D3D11 播放窗口；
  - `remoaster-input` 实现 ViGEmBus P1～P4 虚拟 Xbox 360 手柄、真手柄采集与震动回传；
  - `remoaster-app` 提供可用房主/好友开房直连与座位状态 UI。
  - **Phase 1 验收标准**：两台 Windows 电脑在局域网或虚拟局域网下，能以 720p60 流畅游玩本地双人手柄游戏，有声音与震动反馈，且断线时不会卡死虚拟摇杆。

- **Phase 2 — 零服务端 STUN 穿透 + 防回声 + 键盘与键鼠增强**：
  - `remoaster-net` 补齐并发公共 STUN 探测、NAT 类型诊断、`RM1:` 紧凑口令交换与 IPv6/IPv4 竞速打洞；
  - `remoaster-media` 上线 WGC 单游戏窗口采集与 **WASAPI 进程树级音频隔离（防回声）**；
  - `remoaster-input` 上线 **键盘映射虚拟手柄**、按人独立控制的**真实键鼠透传**与**三道安全护栏**。

- **Phase 3 — 弱网稳态优化与体验打磨**：
  - 增加关键帧/音频轻量 XOR FEC、AIMD 自适应码率调节、可选 HEVC 协商；
  - 完善原生播放窗口内折叠诊断 HUD、Tauri 剪贴板口令自动识别及 ViGEmBus 安装引导体验。
