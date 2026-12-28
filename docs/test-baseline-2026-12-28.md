# ChatGPTnx 测试基线 · 2026-12-28

本地 main 基准为 59a3bcbfab22856ed99d7c7eadd4b90446893233。报告放入 docs/ 供随仓库评审追踪，阅读清单无需访问已忽略的 _wip/。

Python 共 189 个文件，186 个独立入口，3 个辅助夹具。逐文件进程耗时合计 **4535.296 s**。Rust 原样执行 `cargo test --workspace` 墙钟 **199.851 s**，809 通过、22 忽略。另一次串行全量计时 **798.744 s**，文档目标编译失败。两侧有并行，不能把文件累计秒数当作整批墙钟。

## 测量口径

Windows x64、Python 3.13.14、Cargo 1.100.1、安装版 Chrome 无头模式。D 盘临时源码副本由解除跟踪后的 git archive 导出，TEMP、TMP、CODEX_HOME 指向独立目录。预先运行 tools/build.py 和 build_explorer.py，画廊另用 capture_previews.py 和 build_gallery.py。构建未找到 Go，采用 JPEG 回退。

用 perf_counter 从进程启动前计至退出，包含导入与等待。unittest 和独立脚本各最多 3 个进程，接力复跑时另开独立进程，部分时段与 Rust 编译、截图重叠。首轮进程上限 180 s，复跑分批放宽，接力批次单测上限 900 s、脚本 720 s、全量状态栏检查 1500 s。耗时受负载影响。

PYTHONPATH 含用户依赖目录、src、tools、tests 及仓库根。单测执行 python -B -m unittest discover -s tests -p 文件名 -v。其余执行 python -B tests/文件名，按入口指定 Chrome、输出目录或 JSON 路径，设置 NX_BROWSER、NX_BUILD_ROOT 和 NX_SCREENSHOTS。初次试跑因重定向 APPDATA 后丢失用户包、Chrome 拒绝调试而废弃。正式浏览器组用 Playwright 临时配置，单测组显式补回用户包路径。

补测 `orca_schema_loopback.py` 时保持 APPDATA 隔离。此脚本需已安装 Orca 的表定义及配置，两次均报 sqlite3.OperationalError: unable to open database file，按环境失败计入。其余 3 个辅助文件只提供函数、冻结更新器入口或父进程控制的窗口，未将独立空跑计为测试。

按退出码和 unittest 摘要判定结果，脚本未报告用例数时仅给出退出结果。超时计入实际等待。复跑不计入首轮总额。

|入口|文件|通过|部分跳过|全跳过|失败|超时|累计与占比|
|---|---|---|---|---|---|---|---|
|unittest|97|88|1|2|5|1|1150.620 s（25.37%）|
|独立脚本|89|41|0|0|44|4|3384.677 s（74.63%）|
|合计|186|129|1|2|49|5|4535.296 s（100.00%）|

## Python 耗时 Top 20

|文件|首轮秒数及状态|复跑秒数及状态|
|---|---|---|
|`ui_cursor_relay.py`|180.234 超时|20.091 失败|
|`test_workspace_state.py`|180.194 超时|238.709 失败|
|`ui_remote_item211.py`|180.143 超时|167.639 通过|
|`ui_remote_checks.py`|180.119 超时|200.588 通过|
|`ui_status_dock_checks.py`|180.082 超时|267.203 失败|
|`test_orca_handoff.py`|172.110 通过|90.378 通过|
|`ui_remote_item211_recovery.py`|123.914 通过|89.740 通过|
|`ui_remote_order.py`|111.058 失败|90.479 失败|
|`ui_inline_checks.py`|97.845 通过|51.300 通过|
|`ui_final_checks.py`|95.294 失败|49.985 失败|
|`ui_remote_item211_qa.py`|94.457 通过|36.281 通过|
|`ui_settings_checks.py`|90.140 通过|72.058 通过|
|`ui_remote_composer.py`|85.712 通过|70.937 通过|
|`ui_feedback_checks.py`|81.701 通过|81.310 通过|
|`ui_remote_input_guard.py`|78.105 失败|110.450 失败|
|`ui_unification_checks.py`|75.107 通过|63.902 通过|
|`ui_surface_checks.py`|73.987 通过|56.999 通过|
|`ui_remote_proof.py`|70.876 通过|76.086 通过|
|`test_credentials.py`|69.570 通过|131.872 通过|
|`ui_remote_character.py`|66.418 失败|100.478 失败|

## Playwright 与 sleep

直接导入 Playwright 共 43 个，累计 1472.575 s（32.47%）。

`item210_browser.py`、`item58_browser_checks.py`、`item65_browser_checks.py`、`orca_handoff_ui.py`、`provider_billing_browser.py`、`quota_platform_browser.py`、`quota_refresh_browser.py`、`remote_rtc_fixture.py`、`stop_render.py`、`test_remote_relay_e2e.py`、`test_remote_relay_restart.py`、`ui_account_transfer_checks.py`、`ui_codex_download_checks.py`、`ui_data_transfer_checks.py`、`ui_desktop_panel_checks.py`、`ui_item214_desktop_checks.py`、`ui_login_options_checks.py`、`ui_remote_attachments.py`、`ui_remote_character.py`、`ui_remote_composer.py`、`ui_remote_direct_switch.py`、`ui_remote_gallery.py`、`ui_remote_ime.py`、`ui_remote_item207.py`、`ui_remote_item208.py`、`ui_remote_item211.py`、`ui_remote_item211_qa.py`、`ui_remote_item218.py`、`ui_remote_landscape_fullscreen.py`、`ui_remote_mobile_hd.py`、`ui_remote_mobile_mono.py`、`ui_remote_mobile_phase4.py`、`ui_remote_mobile_rescan.py`、`ui_remote_mobile_startup.py`、`ui_remote_mobile_touch.py`、`ui_remote_mobile_upload.py`、`ui_remote_overhaul.py`、`ui_remote_shortcut_rail.py`、`ui_remote_wave.py`、`ui_remote_zoom.py`、`ui_status_dock_checks.py`、`ui_update_notification_checks.py`、`vault_totp_browser.py`。

调用 sleep 共 24 个，累计 557.187 s（12.29%）。

`frozen_update_fixture.py`、`remote_rtc_fixture.py`、`remote_window_fixture.py`、`test_app_bridge.py`、`test_continuation_refactor.py`、`test_core.py`、`test_quota_evidence.py`、`test_refactor.py`、`test_relay_balance.py`、`test_remote_relay_e2e.py`、`test_remote_relay_restart.py`、`test_remote_seamless.py`、`test_remote_wss_idle.py`、`test_stop_retry.py`、`test_updater.py`、`ui_data_transfer_checks.py`、`ui_picker_return.py`、`ui_remote_activation.py`、`ui_remote_item208.py`、`ui_remote_lifecycle.py`、`ui_remote_mobile_fit.py`、`ui_remote_order.py`、`ui_remote_protocol.py`、`ui_remote_static_phone.py`。

按不区分大小写的 playwright 文本匹配，共 45 个，累计 1502.907 s（33.14%）。

用 AST 检查 import/from 和直接或属性调用，忽略注释和字符串。直接导入数超过原预期的 31 个。忽略大小写的文本搜索还会命中 `test_onboarding_view.py`、`ui_remote_lifecycle.py`。经 browser_session 等间接启动也属浏览器检查。两组可重叠，文件用时包含其他操作，不能解读为浏览器或 sleep 自身净耗时。

## 编号验收脚本与删留建议

只分析约定的 9 个 *_checks.py。item210_browser.py 另计入完整清单。下列建议待维护者拍板，本轮不改测试。

|脚本|首轮秒数及状态|检查内容与建议|
|---|---|---|
|`item58_browser_checks.py`|7.850 失败|历史首页逐像素对比阻断后续用量页检查。建议归档版本对比，先保留用量筛选与对比度断言|
|`item63_browser_checks.py`|12.910 失败|桌面和移动端离线交互，保留，核查选择器|
|`item65_browser_checks.py`|6.722 失败|冷启动、配额归属和配对帧几何，保留，复核更新页样式|
|`item66_browser_checks.py`|63.738 通过|用量页导航仍在使用，保留|
|`item71_browser_checks.py`|17.931 失败|平台与账户详情布局，保留，复核混合平台数据|
|`item84_browser_checks.py`|3.438 通过|离线预览首页按钮和账户列表，保留|
|`item87_home_layout_checks.py`|4.559 失败|原生尺寸首页滚动和渐隐，保留，复核 CSS 计算值|
|`item88_browser_checks.py`|9.383 失败|首页、页面过渡和用量卡，保留，核对等待目标|
|`item100_browser_checks.py`|19.624 通过|不同缩放下首页几何和命中，保留|

item58 未随仓库提供指定历史 HTML，选用脚本最近一次修改 2d46c2e9 的父提交 da7e5841 生成对照，深色首页像素差异不能单独证明功能回归。没有已证实可直接删除的完整脚本。

## 复跑与 flaky 迹象

失败、超时及首轮 ≥30 s 的入口均复跑。下表共 82 个复跑入口。“结果变化”仅表示相同入口退出结果不同，事件循环、并发负载和限时都可能影响结果。补充环境变量或放宽超时后通过单列，不能据此认定测试不稳定。

未补充夹具且首轮未超时的结果变化包括`test_resume_flow.py`。

两次均通过且耗时差至少一倍：`ui_remote_item211_qa.py`。

`test_resume_flow.py` 首轮 test_fsync_failure_never_calls_adapter 未抛出预期 OSError，复跑通过。建议优先隔离文件刷盘故障注入。复跑的 `test_workspace_state.py` 跑完 37 项，7 项失败，PowerShell Invoke-Expression 报第 182 行 Unexpected token }，需先核对脚本解析。

`ui_cursor_relay.py` 首轮与复跑均报告 Node ERR_MODULE_NOT_FOUND（缺 ws）。确认依赖错误后于 224.777 s 终止第二次等待。在 tools/nx-relay 按锁文件安装依赖后，表中第三次测量仍在等待 #view 时触发 Page.click 10000 ms 超时。接力浏览器批次启用 PYTHONUTF8=1。

首次浏览器组未定位到共享目录下的 browser_activation、mobile_relay_e2e 可执行夹具。复跑从本次编译的 debug/build 子目录提供 NX_ACTIVATION_EXE 和 NX_RESCAN_HOST。test_remote_relay_e2e 需要 Node 22、npm ci 和显式开关，test_remote_relay_restart 还要求捕获 DLL。test_remote_rust 的跳过项需要 Windows release sidecar 或可信 ABI 2 构建。未开启真实账户或生产环境验收。

|文件|首轮 s|复跑 s|判读或首轮失败点|
|---|---|---|---|
|`browser_checks.py`|24.257 失败|27.276 失败|重复失败|
|`item58_browser_checks.py`|7.850 失败|14.707 失败|重复失败 断言失败|
|`item63_browser_checks.py`|12.910 失败|19.677 失败|重复失败 Page.wait_for_selector: Timeout 6000ms exceeded.|
|`item65_browser_checks.py`|6.722 失败|8.364 失败|重复失败 断言失败|
|`item66_browser_checks.py`|63.738 通过|59.078 通过|通过|
|`item71_browser_checks.py`|17.931 失败|26.771 失败|重复失败 断言失败|
|`item87_home_layout_checks.py`|4.559 失败|6.758 失败|重复失败 断言失败|
|`item88_browser_checks.py`|9.383 失败|24.278 失败|重复失败 Page.wait_for_selector: Timeout 4000ms exceeded.|
|`orca_schema_loopback.py`|1.812 失败|1.937 失败|重复失败 隔离环境无 Orca 库|
|`provider_billing_browser.py`|60.185 失败|60.096 失败|重复失败 Locator.wait_for: Timeout 30000ms exceeded.|
|`quota_layout_checks.py`|44.241 通过|48.378 通过|通过|
|`quota_refresh_browser.py`|50.647 失败|50.080 失败|重复失败 Locator.click: Timeout 30000ms exceeded.|
|`remote_rtc_fixture.py`|9.222 失败|20.043 失败|重复失败 断言失败|
|`test_continuation_refactor.py`|44.856 通过|87.307 通过|通过|
|`test_core.py`|62.903 失败|80.210 失败|重复失败 test_existing_program_is_rejected_without_copying|
|`test_credentials.py`|69.570 通过|131.872 通过|通过|
|`test_feedback.py`|1.323 失败|2.650 失败|重复失败 test_expiration_placeholder_is_plain_noninteractive_text|
|`test_isolated_login.py`|26.457 失败|35.693 失败|重复失败 test_current_reauth_survives_real_switch_script_roundtrip|
|`test_mask_revision.py`|1.456 失败|2.446 失败|重复失败 test_rtc_video_drops_inflight_and_allows_current|
|`test_orca_chat_resume.py`|56.410 通过|88.442 通过|通过|
|`test_orca_contract.py`|55.389 通过|31.354 通过|通过|
|`test_orca_handoff.py`|172.110 通过|90.378 通过|通过|
|`test_remote_routes.py`|46.797 通过|23.994 通过|通过|
|`test_resume_flow.py`|17.861 失败|13.524 通过|结果变化 test_fsync_failure_never_calls_adapter|
|`test_stop_retry.py`|63.419 通过|62.059 通过|通过|
|`test_workspace_state.py`|180.194 超时|238.709 失败|首轮超时，复跑放宽时限|
|`ui_account_transfer_checks.py`|50.020 失败|48.937 失败|重复失败 Page.wait_for_function: Timeout 30000ms exceeded.|
|`ui_codex_download_checks.py`|41.914 通过|29.205 通过|通过|
|`ui_cursor_relay.py`|180.234 超时|20.091 失败|补齐 ws 后等待 #view 超时|
|`ui_data_transfer_checks.py`|41.984 通过|45.350 通过|通过|
|`ui_desktop_panel_checks.py`|62.287 通过|41.254 通过|通过|
|`ui_feedback_checks.py`|81.701 通过|81.310 通过|通过|
|`ui_final_checks.py`|95.294 失败|49.985 失败|重复失败|
|`ui_inline_checks.py`|97.845 通过|51.300 通过|通过|
|`ui_iteration_checks.py`|38.590 通过|48.290 通过|通过|
|`ui_login_options_checks.py`|34.435 通过|28.380 通过|通过|
|`ui_notification_localization.py`|40.961 失败|35.707 失败|重复失败 Page.wait_for_function: Timeout 30000ms exceeded.|
|`ui_picker_checks.py`|10.808 失败|24.084 失败|重复失败 断言失败|
|`ui_picker_return.py`|34.349 通过|37.608 通过|通过|
|`ui_relogin_card_checks.py`|47.382 通过|42.698 通过|通过|
|`ui_remote_activation.py`|19.680 失败|15.904 失败|补充夹具路径 KeyError: 'NX_ACTIVATION_EXE'|
|`ui_remote_attachments.py`|8.222 失败|5.966 失败|重复失败|
|`ui_remote_auxiliary.py`|12.321 失败|11.990 失败|重复失败 Page.wait_for_function: Timeout 5000ms exceeded.|
|`ui_remote_cancel.py`|11.651 失败|8.523 失败|重复失败 断言失败|
|`ui_remote_character.py`|66.418 失败|100.478 失败|重复失败 断言失败|
|`ui_remote_checks.py`|180.119 超时|200.588 通过|首轮超时，复跑放宽时限|
|`ui_remote_cold.py`|14.219 失败|13.458 失败|重复失败 Page.tap: Timeout 5500ms exceeded.|
|`ui_remote_compat.py`|13.435 失败|14.886 失败|重复失败 Page.tap: Timeout 4000ms exceeded.|
|`ui_remote_composer.py`|85.712 通过|70.937 通过|通过|
|`ui_remote_control_session.py`|16.039 失败|15.428 失败|重复失败 Locator.click: Timeout 8000ms exceeded.|
|`ui_remote_frame_binding.py`|12.043 失败|11.556 失败|重复失败 Page.click: Timeout 5000ms exceeded.|
|`ui_remote_gallery.py`|47.158 通过|42.546 通过|通过|
|`ui_remote_gestures.py`|13.594 失败|12.084 失败|重复失败 Page.tap: Timeout 4000ms exceeded.|
|`ui_remote_ime.py`|11.702 失败|13.068 失败|重复失败 断言失败|
|`ui_remote_input_guard.py`|78.105 失败|110.450 失败|重复失败 断言失败|
|`ui_remote_install_manifest.py`|1.820 失败|10.472 通过|补充夹具路径 test_desktop_manifest|
|`ui_remote_item207.py`|12.918 失败|16.845 失败|重复失败 Locator.click: Timeout 6000ms exceeded.|
|`ui_remote_item208.py`|51.733 失败|97.602 失败|重复失败 断言失败|
|`ui_remote_item211.py`|180.143 超时|167.639 通过|首轮超时，复跑放宽时限|
|`ui_remote_item211_qa.py`|94.457 通过|36.281 通过|通过|
|`ui_remote_item211_recovery.py`|123.914 通过|89.740 通过|通过|
|`ui_remote_item218.py`|40.532 通过|28.766 通过|通过|
|`ui_remote_landscape_fullscreen.py`|46.644 通过|58.360 通过|通过|
|`ui_remote_mobile_checks.py`|12.663 失败|11.243 失败|重复失败 Page.wait_for_selector: Timeout 7000ms exceeded.|
|`ui_remote_mobile_design.py`|12.679 失败|12.786 失败|重复失败 Page.click: Timeout 6000ms exceeded.|
|`ui_remote_mobile_fit.py`|6.337 失败|7.590 失败|重复失败 断言失败|
|`ui_remote_mobile_hd.py`|10.985 失败|12.543 失败|重复失败 Locator.tap: Timeout 8000ms exceeded.|
|`ui_remote_mobile_mono.py`|13.531 失败|14.198 失败|重复失败|
|`ui_remote_mobile_phase4.py`|4.220 失败|4.924 失败|重复失败|
|`ui_remote_mobile_rescan.py`|12.995 失败|37.788 部分跳过|补充夹具路径 test_direct_revoked_device_can_scan_again|
|`ui_remote_mobile_touch.py`|14.076 失败|15.449 失败|重复失败 Page.expect_file_chooser: Timeout 6000ms exceeded|
|`ui_remote_mobile_upload.py`|34.757 失败|201.199 失败|补充夹具路径 test_upload_direct_light|
|`ui_remote_order.py`|111.058 失败|90.479 失败|重复失败 断言失败|
|`ui_remote_pad.py`|10.515 失败|8.153 失败|重复失败 断言失败|
|`ui_remote_proof.py`|70.876 通过|76.086 通过|通过|
|`ui_remote_protocol.py`|11.132 失败|26.842 失败|重复失败 Page.wait_for_selector: Timeout 4500ms exceeded.|
|`ui_remote_shortcut_rail.py`|11.268 失败|12.265 失败|重复失败 断言失败|
|`ui_remote_static_phone.py`|5.221 失败|4.847 失败|重复失败|
|`ui_settings_checks.py`|90.140 通过|72.058 通过|通过|
|`ui_status_dock_checks.py`|180.082 超时|267.203 失败|首轮超时，复跑放宽时限|
|`ui_surface_checks.py`|73.987 通过|56.999 通过|通过|
|`ui_unification_checks.py`|75.107 通过|63.902 通过|通过|

放宽时限后，`ui_status_dock_checks.py --all` 跑完 1,272 个场景，24 个报告 button-gap。涉及 available、downloading、ready、blocked、source、notes 六个版本更新场景的明暗主题及两种材质。建议先核对更新页按钮间距约定，再决定是否调整断言。

## Rust workspace

在 rust/ 原样运行 `cargo test --workspace` 返回 0。共享目标目录、离线依赖、测试调试信息关闭。199.851 s 中，启动到 Cargo Finished 为 81.614 s（40.84%），其后 118.237 s（59.16%），libtest 报告的执行时间合计 85.44 s。下表两次运行的通过、失败、忽略数一致，时间分别列出。

在 rust/ 设置 CARGO_TARGET_DIR 为 D:/Programs/AppLab/ChatGPTnx/_wip/shared-target、CARGO_PROFILE_TEST_DEBUG=0、CARGO_NET_OFFLINE=true，运行 cargo test --workspace --no-fail-fast -- --test-threads=1。关闭调试信息，串行执行以便测量完成间隔，单个目标失败后继续其他目标。

串行全量计时总计 798.744 s。到 Cargo Finished 为止的编译准备 241.029 s（30.18%），之后 557.715 s（69.82%）。其中 libtest 各目标报告的纯执行时间合计 492.99 s，其余为进程启动、rustdoc 和调度等开销。时间保留 libtest 原有精度，0.00 表示低于显示精度。

|crate|通过|失败|忽略|默认并发 s|串行 s|最小 CI 选择依据|
|---|---|---|---|---|---|---|
|nx-continuation|55|0|0|2.09|8.83|纳入，基于 vault 的接续逻辑|
|nx-desktop|601|0|14|72.49|443.64|排除，含 Win32 桌面、str0m 与完整资源构建，耗时最高|
|nx-media|7|0|0|0.00|0.00|纳入，媒体处理与协议|
|nx-proto|5|0|0|0.00|0.02|纳入，协议类型|
|nx-providers|34|0|0|3.07|8.42|纳入，Windows 条件依赖 curl、WinHTTP|
|nx-relay|21|0|0|6.79|28.99|纳入，标准库中继与平台条件实现|
|nx-remote|7|0|0|0.51|0.71|排除，依赖 nx-win 和 Windows 管道|
|nx-session|7|0|0|0.00|0.05|纳入，依赖 proto 的会话逻辑|
|nx-transport|3|0|0|0.04|0.05|纳入，依赖 proto 和 media 的传输逻辑|
|nx-vault|27|0|0|0.38|1.57|纳入，含 Windows DPAPI 和原子写入分支|
|nx-win|42|0|8|0.07|0.71|排除，Win32、DWM、D3D 与窗口测试|
|合计|809|0|22|85.44|492.99||

**串行计时命令退出 101**。上述数字为返回 libtest 摘要的测试，另有两个文档目标在编译期失败。nx-desktop 报 error[E0463]: can’t find crate for nx_providers 和 str0m，nx-providers 报 error[E0463]: can’t find crate for curl。未观察到 GUI、提权或低完整性导致的执行失败。

单独执行 cargo test --workspace --doc --no-fail-fast 复核，213.010 s，返回 0。

**Rust flaky 迹象**。另一次全量运行在 155.634 s 退出 101，nx-desktop 的 `native_cli_timeout_cleans_up_pipe_holding_descendant` 报 descendant never started, test did not exercise cleanup（account_switch_resume.rs:4831）。串行与最终默认并发运行均通过。建议复核子进程启动等待条件。另一次链接报 LNK1104，无法打开 mobile_relay_e2e 可执行文件，属于构建失败，未计作测试断言。

### 串行最慢 10 项

对串行 libtest 的每条测试结果行加 perf_counter 时间戳，取相邻完成行间隔，首项从 running 行开始。包含输出和调度开销，不能视为测试函数内部 CPU 时间。

|crate|用例|完成间隔 s|
|---|---|---|
|nx-desktop|`desktop_turn_after_orca_creation_is_bound_at_switch_only_with_current_process_proof`|27.321|
|nx-desktop|`desktop_resume::replay::independent_failure_rejects_conflicting_inputs`|24.263|
|nx-desktop|`switch_watch_observes_sqlite_commits_and_wal_recreation`|21.623|
|nx-desktop|`relay_winhttp::tests::secure_websocket_falls_back_only_when_connect_does_not_answer`|15.745|
|nx-desktop|`desktop_resume::replay::strict_object_second_limit_sends_once_and_keeps_final_guards`|11.320|
|nx-relay|`healthz_and_asset_digest_verification_fail_closed`|9.037|
|nx-desktop|`desktop_resume::replay::independent_failure_rejects_stale_or_occupied_targets`|8.493|
|nx-desktop|`unified_orca_waits_for_exclusive_start_and_replays_only_the_original_request`|8.377|
|nx-desktop|`running_uninstall_helper_removes_staging_after_exit`|7.578|
|nx-desktop|`plus_pro_plus_captures_each_failed_successor_once`|7.259|

## 最小 CI 和逐文件清单

Python 仅选基线全通过、无跳过、无需 Windows 桌面、浏览器或外部服务的短单元测试。其余按本轮未纳入的原因逐项列明，桌面夹具分类不等于已证明 Linux 一定失败。Rust 选 Windows runner 运行 8 个核心 crate 的单元及集成测试，覆盖条件编译的凭据与网络实现。用 --tests 明确排除上述文档目标。两项并行，10 分钟为目标，远端冷缓存仍待验证。

本机 Windows 干净源码副本的 CI 命令结果如下。Python 3.13 以 src、tests、tools 为模块搜索路径，44 项通过，用时 4.331 s。Rust 测试调试信息关闭，使用空编译目录和本机已有依赖包，159 项通过，用时 118.671 s。两者均无失败或跳过，时间不含 Actions 配置和依赖下载。Ubuntu 和远端 Windows runner 均待验证。

```sh
python -B -m unittest test_build_dependencies test_diagnostics test_mobile_ui test_task_metadata test_totp
cd rust
cargo test --locked --tests -p nx-proto -p nx-session -p nx-media -p nx-transport -p nx-vault -p nx-continuation -p nx-providers -p nx-relay
```

文件名均相对 tests/。数字列为 unittest 通过／失败含错误／跳过，破折号表示没有可用的用例统计。未独立执行的 3 个夹具无耗时，不计作通过。

|文件|首轮 s 及状态|通过/失败/跳过|CI 纳入或排除原因|
|---|---|---|---|
|`browser_checks.py`|24.257 失败|—|浏览器或其 UI 夹具|
|`character_probe.py`|辅助文件|—|仅导出移动动画插桩函数|
|`frozen_update_fixture.py`|辅助文件|—|依赖冻结更新器、父进程及确认参数|
|`gallery_checks.py`|27.995 通过|—|浏览器或其 UI 夹具|
|`item100_browser_checks.py`|19.624 通过|—|浏览器或其 UI 夹具|
|`item210_browser.py`|9.649 通过|—|直接导入 Playwright|
|`item58_browser_checks.py`|7.850 失败|—|直接导入 Playwright|
|`item63_browser_checks.py`|12.910 失败|—|浏览器或其 UI 夹具|
|`item65_browser_checks.py`|6.722 失败|—|直接导入 Playwright|
|`item66_browser_checks.py`|63.738 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`item71_browser_checks.py`|17.931 失败|—|浏览器或其 UI 夹具|
|`item84_browser_checks.py`|3.438 通过|—|浏览器或其 UI 夹具|
|`item87_home_layout_checks.py`|4.559 失败|—|浏览器或其 UI 夹具|
|`item88_browser_checks.py`|9.383 失败|—|浏览器或其 UI 夹具|
|`orca_handoff_ui.py`|7.688 通过|—|直接导入 Playwright|
|`orca_schema_loopback.py`|1.812 失败|—|需 Windows Orca 安装库表结构|
|`provider_billing_browser.py`|60.185 失败|—|直接导入 Playwright，首轮达到 30 s|
|`quota_layout_checks.py`|44.241 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`quota_platform_browser.py`|13.809 通过|—|直接导入 Playwright|
|`quota_refresh_browser.py`|50.647 失败|—|直接导入 Playwright，首轮达到 30 s|
|`remote_rtc_fixture.py`|9.222 失败|—|直接导入 Playwright|
|`remote_window_fixture.py`|4.359 通过|—|Windows 窗口捕获|
|`remote_wss_fixture.py`|辅助文件|—|由 WSS 父测试控制 Tk 视频窗口及 stdin|
|`stop_render.py`|8.795 通过|—|直接导入 Playwright|
|`test_acceptance.py`|0.763 通过|4/0/0|桌面服务、额度或切号夹具|
|`test_account_transfer.py`|2.144 通过|13/0/0|桌面凭据、账户或备份夹具|
|`test_app_bridge.py`|3.022 通过|28/0/0|Windows 桌面、安装或窗口集成|
|`test_authenticator_import.py`|0.521 通过|11/0/0|桌面凭据、账户或备份夹具|
|`test_backup.py`|8.784 通过|16/0/0|桌面凭据、账户或备份夹具|
|`test_backup_validation.py`|1.013 通过|8/0/0|桌面凭据、账户或备份夹具|
|`test_build.py`|0.855 通过|5/0/0|Windows 构建或源码打包集成|
|`test_build_dependencies.py`|0.791 通过|4/0/0|纳入|
|`test_continuation_contract.py`|2.161 通过|18/0/0|桌面接续、历史或工作区依赖|
|`test_continuation_presenter.py`|0.999 通过|1/0/0|桌面接续、历史或工作区依赖|
|`test_continuation_refactor.py`|44.856 通过|37/0/0|桌面接续、历史或工作区依赖，首轮达到 30 s|
|`test_core.py`|62.903 失败|198/4/0|基线有失败，见复跑表，首轮达到 30 s|
|`test_credential_import.py`|1.333 通过|5/0/0|桌面凭据、账户或备份夹具|
|`test_credential_recovery.py`|0.973 通过|3/0/0|桌面凭据、账户或备份夹具|
|`test_credentials.py`|69.570 通过|11/0/0|桌面凭据、账户或备份夹具，首轮达到 30 s|
|`test_desktop_location.py`|0.935 通过|10/0/0|Windows 桌面、安装或窗口集成|
|`test_desktop_resume.py`|1.358 通过|4/0/0|Windows 桌面、安装或窗口集成|
|`test_diagnostics.py`|0.719 通过|4/0/0|纳入|
|`test_early_anchor.py`|3.198 通过|35/0/0|桌面接续、历史或工作区依赖|
|`test_external_avoidance.py`|6.280 通过|17/0/0|桌面服务、额度或切号夹具|
|`test_feedback.py`|1.323 失败|8/1/0|基线有失败，见复跑表|
|`test_hardening_integration.py`|4.606 通过|7/0/0|桌面服务、额度或切号夹具|
|`test_http_query.py`|6.670 通过|52/0/0|桌面服务、额度或切号夹具|
|`test_inline_iteration.py`|9.506 通过|40/0/0|桌面 UI、资源或脚本集成|
|`test_installation.py`|17.141 通过|8/0/0|Windows 桌面、安装或窗口集成|
|`test_isolated_login.py`|26.457 失败|30/1/0|基线有失败，见复跑表|
|`test_item66.py`|1.606 通过|11/0/0|桌面 UI、资源或脚本集成|
|`test_limit_watch.py`|2.289 通过|7/0/0|桌面服务、额度或切号夹具|
|`test_login_completion.py`|6.975 通过|15/0/0|桌面服务、额度或切号夹具|
|`test_mask_revision.py`|1.456 失败|24/1/0|基线有失败，见复跑表|
|`test_mfa_migration.py`|0.580 通过|15/0/0|桌面凭据、账户或备份夹具|
|`test_mobile_bridge.py`|1.444 通过|21/0/0|桌面远控生命周期|
|`test_mobile_ui.py`|0.872 通过|9/0/0|纳入|
|`test_multi_agent_usage.py`|2.432 通过|11/0/0|桌面服务、额度或切号夹具|
|`test_native_panel.py`|0.874 通过|51/0/0|Windows 桌面、安装或窗口集成|
|`test_onboarding_view.py`|0.864 通过|7/0/0|桌面 UI、资源或脚本集成|
|`test_orca_chat_resume.py`|56.410 通过|81/0/0|桌面接续、历史或工作区依赖，首轮达到 30 s|
|`test_orca_contract.py`|55.389 通过|37/0/0|桌面接续、历史或工作区依赖，首轮达到 30 s|
|`test_orca_handoff.py`|172.110 通过|86/0/0|桌面接续、历史或工作区依赖，首轮达到 30 s|
|`test_package.py`|5.144 通过|2/0/0|Windows 构建或源码打包集成|
|`test_panel_toggle.py`|1.133 通过|11/0/0|Windows 桌面、安装或窗口集成|
|`test_quota_evidence.py`|5.821 通过|31/0/0|桌面服务、额度或切号夹具|
|`test_refactor.py`|4.481 通过|26/0/0|桌面 UI、资源或脚本集成|
|`test_relay_balance.py`|27.115 通过|27/0/0|桌面服务、额度或切号夹具|
|`test_relay_optimizations.py`|18.326 通过|20/0/0|桌面服务、额度或切号夹具|
|`test_relay_scopes.py`|14.775 通过|25/0/0|桌面服务、额度或切号夹具|
|`test_relay_selections.py`|21.122 通过|20/0/0|桌面服务、额度或切号夹具|
|`test_relogin_card.py`|0.923 通过|14/0/0|桌面服务、额度或切号夹具|
|`test_remote.py`|5.910 通过|10/0/0|Windows 桌面、安装或窗口集成|
|`test_remote_auth.py`|5.198 通过|3/0/0|桌面远控、窗口或传输集成|
|`test_remote_control.py`|8.723 通过|17/0/0|桌面远控、窗口或传输集成|
|`test_remote_cursor.py`|3.203 通过|4/0/0|桌面远控、窗口或传输集成|
|`test_remote_gesture.py`|2.874 通过|13/0/0|桌面远控、窗口或传输集成|
|`test_remote_input.py`|2.091 通过|8/0/0|桌面远控、窗口或传输集成|
|`test_remote_persist.py`|7.905 通过|19/0/0|桌面远控、窗口或传输集成|
|`test_remote_picker.py`|2.391 通过|39/0/0|Windows HWND 选择器|
|`test_remote_picker_boundaries.py`|2.125 通过|27/0/0|Windows HWND 选择器|
|`test_remote_picker_cascade.py`|1.899 通过|13/0/0|Windows HWND 选择器|
|`test_remote_picker_lifetime.py`|1.930 通过|12/0/0|Windows HWND 选择器|
|`test_remote_picker_return_order.py`|1.873 通过|19/0/0|Windows HWND 选择器|
|`test_remote_relay.py`|5.253 通过|16/0/0|桌面远控、窗口或传输集成|
|`test_remote_relay_e2e.py`|2.216 全跳过|0/0/5|直接导入 Playwright|
|`test_remote_relay_restart.py`|5.808 全跳过|0/0/1|直接导入 Playwright|
|`test_remote_replay.py`|4.684 通过|7/0/0|桌面远控、窗口或传输集成|
|`test_remote_routes.py`|46.797 通过|11/0/0|桌面远控、窗口或传输集成，首轮达到 30 s|
|`test_remote_rtc.py`|2.663 通过|6/0/0|桌面远控、窗口或传输集成|
|`test_remote_rust.py`|1.543 部分跳过|3/0/7|需 Windows Rust 二进制|
|`test_remote_seamless.py`|7.573 通过|22/0/0|桌面远控、窗口或传输集成|
|`test_remote_stream.py`|14.117 通过|21/0/0|桌面远控、窗口或传输集成|
|`test_remote_ui_contract.py`|3.574 通过|9/0/0|导入桌面远控与二维码实现|
|`test_remote_windows.py`|2.715 通过|20/0/0|桌面远控、窗口或传输集成|
|`test_remote_wss_idle.py`|2.648 通过|7/0/0|桌面远控、窗口或传输集成|
|`test_remote_wss_video.py`|2.510 通过|12/0/0|桌面远控、窗口或传输集成|
|`test_reset_credits.py`|8.210 通过|12/0/0|桌面服务、额度或切号夹具|
|`test_resume_context.py`|1.753 通过|13/0/0|Windows 桌面、安装或窗口集成|
|`test_resume_flow.py`|17.861 失败|27/1/0|基线有失败，见复跑表|
|`test_settings_iteration.py`|11.767 通过|7/0/0|桌面 UI、资源或脚本集成|
|`test_stop_retry.py`|63.419 通过|23/0/0|桌面远控生命周期，首轮达到 30 s|
|`test_stop_storage.py`|1.868 通过|12/0/0|桌面远控生命周期|
|`test_subagent_resume.py`|1.545 通过|2/0/0|桌面接续、历史或工作区依赖|
|`test_surface_build.py`|1.034 通过|5/0/0|Windows 构建或源码打包集成|
|`test_task_metadata.py`|2.037 通过|16/0/0|纳入|
|`test_terminal_resume.py`|1.535 通过|2/0/0|桌面接续、历史或工作区依赖|
|`test_totp.py`|0.403 通过|11/0/0|纳入|
|`test_trayicon.py`|0.677 通过|11/0/0|Windows 桌面、安装或窗口集成|
|`test_ui_iteration.py`|0.968 通过|11/0/0|桌面 UI、资源或脚本集成|
|`test_unification.py`|1.019 通过|9/0/0|桌面 UI、资源或脚本集成|
|`test_update_shutdown.py`|0.832 通过|4/0/0|Windows 桌面、安装或窗口集成|
|`test_updater.py`|2.784 通过|25/0/0|Windows 桌面、安装或窗口集成|
|`test_usage.py`|12.917 通过|69/0/0|桌面服务、额度或切号夹具|
|`test_vault.py`|1.074 通过|15/0/0|桌面凭据、账户或备份夹具|
|`test_vault_fill.py`|2.231 通过|13/0/0|桌面凭据、账户或备份夹具|
|`test_vault_flow.py`|2.455 通过|18/0/0|桌面凭据、账户或备份夹具|
|`test_win_compat.py`|2.073 通过|10/0/0|Windows 桌面、安装或窗口集成|
|`test_window_corners.py`|1.489 通过|11/0/0|Windows 桌面、安装或窗口集成|
|`test_window_material.py`|1.232 通过|16/0/0|Windows 桌面、安装或窗口集成|
|`test_workspace_state.py`|180.194 超时|—|桌面接续、历史或工作区依赖，首轮达到 30 s|
|`ui_account_transfer_checks.py`|50.020 失败|—|直接导入 Playwright，首轮达到 30 s|
|`ui_codex_download_checks.py`|41.914 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_cursor_relay.py`|180.234 超时|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_data_transfer_checks.py`|41.984 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_desktop_panel_checks.py`|62.287 通过|4/0/0|直接导入 Playwright，首轮达到 30 s|
|`ui_feedback_checks.py`|81.701 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_final_checks.py`|95.294 失败|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_inline_checks.py`|97.845 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_item214_desktop_checks.py`|22.179 通过|6/0/0|直接导入 Playwright|
|`ui_iteration_checks.py`|38.590 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_login_options_checks.py`|34.435 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_menu_checks.py`|16.437 通过|—|浏览器或其 UI 夹具|
|`ui_notification_localization.py`|40.961 失败|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_picker_checks.py`|10.808 失败|—|浏览器或其 UI 夹具|
|`ui_picker_return.py`|34.349 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_refactor_checks.py`|24.893 通过|—|浏览器或其 UI 夹具|
|`ui_relogin_card_checks.py`|47.382 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_remote_activation.py`|19.680 失败|—|浏览器或其 UI 夹具|
|`ui_remote_attachments.py`|8.222 失败|—|直接导入 Playwright|
|`ui_remote_auxiliary.py`|12.321 失败|—|浏览器或其 UI 夹具|
|`ui_remote_cancel.py`|11.651 失败|—|浏览器或其 UI 夹具|
|`ui_remote_character.py`|66.418 失败|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_checks.py`|180.119 超时|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_remote_cold.py`|14.219 失败|—|浏览器或其 UI 夹具|
|`ui_remote_compat.py`|13.435 失败|—|浏览器或其 UI 夹具|
|`ui_remote_composer.py`|85.712 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_control_session.py`|16.039 失败|—|浏览器或其 UI 夹具|
|`ui_remote_direct_switch.py`|7.373 通过|—|直接导入 Playwright|
|`ui_remote_frame_binding.py`|12.043 失败|—|浏览器或其 UI 夹具|
|`ui_remote_gallery.py`|47.158 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_gestures.py`|13.594 失败|—|浏览器或其 UI 夹具|
|`ui_remote_ime.py`|11.702 失败|—|直接导入 Playwright|
|`ui_remote_input_guard.py`|78.105 失败|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_remote_install_manifest.py`|1.820 失败|0/2/0|浏览器或其 UI 夹具|
|`ui_remote_item207.py`|12.918 失败|—|直接导入 Playwright|
|`ui_remote_item208.py`|51.733 失败|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_item211.py`|180.143 超时|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_item211_qa.py`|94.457 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_item211_recovery.py`|123.914 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_remote_item218.py`|40.532 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_landscape_fullscreen.py`|46.644 通过|—|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_lifecycle.py`|29.468 通过|—|浏览器或其 UI 夹具|
|`ui_remote_mobile_checks.py`|12.663 失败|—|浏览器或其 UI 夹具|
|`ui_remote_mobile_design.py`|12.679 失败|—|浏览器或其 UI 夹具|
|`ui_remote_mobile_fit.py`|6.337 失败|—|浏览器或其 UI 夹具|
|`ui_remote_mobile_hd.py`|10.985 失败|—|直接导入 Playwright|
|`ui_remote_mobile_mono.py`|13.531 失败|—|直接导入 Playwright|
|`ui_remote_mobile_phase4.py`|4.220 失败|—|直接导入 Playwright|
|`ui_remote_mobile_rescan.py`|12.995 失败|0/5/1|直接导入 Playwright|
|`ui_remote_mobile_startup.py`|17.372 通过|—|直接导入 Playwright|
|`ui_remote_mobile_touch.py`|14.076 失败|—|直接导入 Playwright|
|`ui_remote_mobile_upload.py`|34.757 失败|0/11/0|直接导入 Playwright，首轮达到 30 s|
|`ui_remote_order.py`|111.058 失败|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_remote_overhaul.py`|20.737 通过|—|直接导入 Playwright|
|`ui_remote_pad.py`|10.515 失败|—|浏览器或其 UI 夹具|
|`ui_remote_proof.py`|70.876 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_remote_protocol.py`|11.132 失败|—|浏览器或其 UI 夹具|
|`ui_remote_shortcut_rail.py`|11.268 失败|—|直接导入 Playwright|
|`ui_remote_static_phone.py`|5.221 失败|—|浏览器或其 UI 夹具|
|`ui_remote_wave.py`|22.537 通过|—|直接导入 Playwright|
|`ui_remote_zoom.py`|24.663 通过|—|直接导入 Playwright|
|`ui_resume_checks.py`|11.261 通过|—|浏览器或其 UI 夹具|
|`ui_settings_checks.py`|90.140 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_status_dock_checks.py`|180.082 超时|—|直接导入 Playwright，首轮达到 30 s|
|`ui_surface_checks.py`|73.987 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_unification_checks.py`|75.107 通过|—|浏览器或其 UI 夹具，首轮达到 30 s|
|`ui_update_notification_checks.py`|9.987 通过|—|直接导入 Playwright|
|`vault_totp_browser.py`|6.945 通过|—|直接导入 Playwright|
