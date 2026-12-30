# nx 0.1.8 纯 Rust 桌面端 + Node 云中继

工作区使用 Rust 2021，桌面端由 `crates/nx-desktop/Cargo.toml` 定义，使用内嵌 WebView2 界面。公网接力由线上 Node 服务 `tools/nx-relay/server.mjs` 提供。

## 工作区

| Crate | 职责 |
|---|---|
| nx-desktop | Windows 窗口与托盘、WebView2、自动更新、手机直连与云中继客户端 |
| nx-vault | 账号凭据、快照、额度策略与设置 |
| nx-providers | 各服务的用量与额度查询 |
| nx-continuation | 任务归属、接续记录与恢复 |
| nx-proto | 消息格式与能力协商 |
| nx-session | 会话授权、租约与请求编号 |
| nx-media | 帧队列、关键帧和画质 |
| nx-transport | TCP 回环传输、心跳与撤销 |
| nx-win | Windows 窗口枚举、计时与采集 |
| nx-remote | 远控会话与 Windows 命名管道 |

## Windows 桌面构建

安装 Rust x64 MSVC 工具链和 Windows 10 或 11 SDK，必要时将 `NX_RC` 指向 x64 目录的 `rc.exe`。单文件构建使用 Microsoft.Web.WebView2 1.0.3856.49。将环境变量 `NX_WEBVIEW2_LIB` 指向该 NuGet 包内 `build/native/x64/WebView2LoaderStatic.lib` 的绝对路径，再从仓库根目录运行 `build.cmd`。构建脚本会校验加载器的 SHA-256。未指定静态库时，开发版从程序目录或系统目录加载 `WebView2Loader.dll`。两种模式都需要已安装的 WebView2 Runtime。

隔离窗口测试要求 `NX_PANEL_FIXTURE` 指向 D 盘任务工作区下的专用测试目录。动态模式还需在该目录放置相同版本的加载器 DLL。执行 `cargo test --locked --offline -p nx-desktop --lib private_panel_round_trip -- --ignored --test-threads=1`，测试使用独立的 InPrivate 配置和空数据服务，验证页面握手、请求应答、并发限制及外部导航拦截。

## nx-vault 要点

- DPAPI 仅使用当前 Windows 用户范围（`CRYPTPROTECT_UI_FORBIDDEN`，不加 `LOCAL_MACHINE`），熵固定为 `ChatGPTnx credentials v1`，信封格式为 `{"chatgptnx_credential":1,"protection":"dpapi-current-user","data":"..."}`。
- 凭据路径在任何 I/O 前拒绝符号链接、重解析点与多重硬链接；私有目录/文件使用仅当前用户、`SYSTEM`、`Administrators` 的受保护 DACL。
- 写入流程：同目录独占临时文件 → `fsync` → 读回校验/可选保留时间戳 → 原子替换；Windows 共享冲突按有界退避重试，失败保留原始字节并清理临时文件。
- `CredentialFacts` 从同一打开句柄读取字节与 mtime，计算原始字节摘要、解密文档摘要、`account_key`（`sub|workspace`，无主体时 fail-closed）与 `commit_fence = mtime_ns / 1_000_000`。
- 额度策略覆盖 `complete_windows` / 耗尽证据 / 后端允许或可用 credits 覆盖百分比、Plus/Pro 排序层级、显式挑选与 Pro/Plus 保留、余额均衡目标、模型拒绝与切换上限、以及自动/恢复/刷新冷却与单轮耗尽记录。
- 所有 JSON 读写遵循 UTF-8、CRLF、Unicode 转义和数值类型约定（UTF-8 BOM、CRLF、Unicode 转义、整型/浮点区分、对象键顺序无关比较）。

## nx-continuation 要点

- **归属**：`classify_ownership("orca", role)` 只把 `structworker` 判为 `orca_native`；`local_bot_home`、`bot_thread`、`external_bot_thread`、`ordinary_chat`、桌面与 CLI 均由 nx 接续；未知角色或派工状态返回 `unknown` + `orca_dispatch_unknown`，`split_client_owned_events` 以同一分类器切分事件。
- **接续安全规则**：
  - `send_once.jsonl` 只追加认领；认领前 `fsync`，崩溃后 `sending` 或已认领的 `queued` 行变为 `failed` + `unresolved`（“发送结果待核实”），不会重发；不完整尾行在下次追加前截断；`manual_ack` / `pre_send_abort` 必须匹配现有 claim 才能释放。
  - 切换前未确认凭据保持待定（`queued` + `orca_credentials_unconfirmed`，原生角色为 `delegated`），不会提前显示“未发送”。
  - `apply_commit` 验证切换前摘要、目标文档摘要与存活凭据后立即记录 `SwitchFact` 并推进匹配的待定/已排队行，不依赖逐会话 owner 证明；原生角色直接 `delegated`。
  - `evaluate_held_notice` 仅允许恰好一张未编辑、无人值守、提交前（`accepted_at < commit_fence`）的 `trusted-local:orchestration:session:<sid>` 队列卡片，且状态序号必须为 `sequence - 1`；混合队列、人工卡片、未知来源、手动暂停与任何字段编辑均拒绝。
  - `prove_old_process` / `limit_switch` / `dispatch_fence_guard` 要求旧进程启动时间、运行时栅栏、绑定账号与 `auth.json` mtime 栅栏全部一致；同字节回滚（摘要相同但 mtime 变新）与目标不匹配均 fail-closed。
  - `prepare_missed_review` 仅重评估未被认领、未解决、非隐藏/暂停、最新失败回合的合格行，按 `ReviewAttempts` 有界指数退避（3s 起、每次翻倍、上限 60s）。
- 错误分类覆盖 `orca_schema_drift`、`orca_dispatch_unknown`、`orca_queue_pending`、`orca_state_pending`、`orca_credentials_unconfirmed` 等全部既有 reason code 与中文提示；`recheck` 对可复核状态给出 `wake_at = now + 3s` 与 30 秒窗口。

## 验证

桌面端的中继集成测试会启动本地 Node 服务。安装 Node.js 22 或更新版本，在仓库根目录运行 `npm ci --ignore-scripts --prefix tools/nx-relay`，然后在 `rust/` 下执行以下命令。

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`nx-vault` 与 `nx-continuation` 的兼容性测试只使用合成 fixture（写入 `target/tmp`），不读取或修改真实 `~/.codex/auth.json`。

## Windows 子进程

- `crates/nx-win` 提供 QPC 微秒时钟和窗口目录，以 HWND、PID、进程创建时间识别窗口。持续近黑且尺寸稳定时仅请求一次探测，探测间隔至少 5 秒。Windows x64 的 `native::Backend` 动态加载可信绝对路径下的 ABI 2 辅助库。每次切窗重新打开窗口并核对身份，采集票据绑定授权代次、窗口修订号和序号。编码时辅助库从 WGC 取帧，经 D3D11 转换后交给硬件 MFT。采样时间取自 WGC，Annex B 码流中只有带 SPS、PPS 的 IDR 才标为独立帧。
- `crates/nx-remote` 包含会话状态机和单连接 Windows 命名管道服务。默认传合成帧，输入仅校验和去重，不注入系统事件。

运行 `cargo build -p nx-remote` 或 `cargo build --release -p nx-remote`，生成 `target/debug/nx-remote.exe` 或 `target/release/nx-remote.exe`。执行 `cargo test -p nx-remote --test pipe` 可验证真实管道和子进程退出。

宿主以 `nx-remote.exe --private-stdio` 启动子进程，将 stdout 接到私有匿名管道。先读以 LF 结束的管道名，再读 32 字节随机 nonce，禁止记录启动输出。宿主打开该本地双向管道，先原样写入 nonce，再发送 v2 消息。服务端限制当前用户 SID 和 Windows 会话，拒绝远程客户端。

1. `Hello` 使用合成编码位 `0x80000000`，收到 `Capabilities` 后发送非零 `AuthEpoch`，以回显确认。当前实验约定租约编号等于该代次。
2. `TargetSwitch` 的修订号从 1 递增。每次切换后从序号 1 的关键帧开始，收到匹配的 `Presented` 确认后发送下一帧。输入通过校验时模拟返回 `InputExecuted`，拒绝时只返回 `Received`。
3. 连接、握手、授权共用 5 秒初始期限。授权后建议每秒发送携带当前代次的 `Heartbeat`。撤销、5 秒超时、协议错误或断管均清空会话并退出。重新授权需新建进程。

可选探测时，将 `NX_CAPTURE_DLL` 设为本仓库当前源码构建的可信 `nx_capture.dll` 绝对路径，运行 `cargo test -p nx-win native::probe -- --nocapture`。探测只打开测试线程自建的屏幕外窗口。未指定 DLL 时跳过，桌面、采集或硬件编码不可用时输出原因。旧版 DLL 可能缺少 `h264_last_ticks`。`capture_set_fence` 视为 ABI 2 可选扩展；缺失时稀疏窗口刷新会重建采集与编码器并强制关键帧。
