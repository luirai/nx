//! Native ChatGPTnx desktop entry point. The panel and tray share one
//! Windows message loop. Headless checks never create the panel.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod crash_trace;
use crash_trace::Failure;
use nx_desktop::assets::PRODUCT_VERSION;
use nx_desktop::bridge::{self, Bridge, BridgeCheck};
use nx_desktop::lifecycle::{self, Environment, OnceStatus, SingleInstancePort, StartupRoute};
use nx_desktop::ports::Ports;
use nx_desktop::service::Service;
use nx_desktop::shell::Win32TraySignal;
use nx_desktop::webview_host::{DynamicWebView2Host, WebViewConfig, WebViewRuntime};
#[cfg(unix)]
use nx_desktop::webview_host::UnixWebViewHost;

use nx_vault::json::Json;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Panel host for this platform: WebView2 on Windows, wry on Unix.
#[cfg(windows)]
type PanelHost = DynamicWebView2Host;
#[cfg(unix)]
type PanelHost = UnixWebViewHost;

#[cfg(windows)]
type SingleInstance = lifecycle::Win32SingleInstance;
#[cfg(unix)]
type SingleInstance = lifecycle::UnixSingleInstance;

fn panel_host(root: &Path) -> PanelHost {
    #[cfg(windows)]
    {
        DynamicWebView2Host::new().with_profile(root.join("_wip").join("webview2"))
    }
    #[cfg(unix)]
    {
        // wry WebContext data directory under the app root (portable
        // layout, same as Windows); created 0700 by the host.
        UnixWebViewHost::new().with_profile(root.join("_wip").join("webview"))
    }
}

fn print_json(value: &Json) -> std::io::Result<()> {
    let text = value.to_compact().map_err(std::io::Error::other)?;
    println!("{text}");
    Ok(())
}

fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".codex")
        })
}

fn desktop_service(root: &Path) -> Result<Service, String> {
    let mut ports = Ports::headless();
    ports.process = Box::new(nx_desktop::ports::NativeProcess);
    #[cfg(windows)]
    {
        ports.http = Box::new(nx_desktop::quota_net::WinHttpPort);
    }
    ports.orca = Box::new(nx_desktop::OrcaRead::system().with_store_dir(root.join("_data")));
    let mut service = Service::open(root, codex_home(), ports)?;
    let cli = std::env::var_os("LOCALAPPDATA")
        .map(|local| PathBuf::from(local).join("Programs/orca/resources/bin/orca.exe"))
        .unwrap_or_default();
    #[cfg(windows)]
    service.enable_hotkeys();
    #[cfg(windows)]
    service.enable_quota_schedule();
    service.enable_bot_poll(cli);
    Ok(service)
}

fn once_status(root: &Path) -> OnceStatus {
    let data = match Service::open(root, codex_home(), Ports::headless()) {
        Ok(service) => service.get_data(false),
        Err(_) => Service::new().get_data(false),
    };
    let account_count = data
        .get("accounts")
        .and_then(Json::as_array)
        .map_or(0, |accounts| accounts.len());
    let current_account_detected = data
        .get("current")
        .is_some_and(|current| !current.is_null());
    OnceStatus {
        account_count,
        current_account_detected,
    }
}

fn bridge_check() -> i32 {
    let mut bridge = Bridge::new(Service::new());
    match bridge::self_check(&mut bridge) {
        Ok(BridgeCheck {
            methods,
            implemented,
            unavailable,
        }) => {
            let _ = print_json(&Json::object([
                ("ok", Json::Bool(true)),
                ("version", Json::from(PRODUCT_VERSION)),
                ("methods", Json::Int(methods as i64)),
                ("implemented", Json::Int(implemented as i64)),
                ("unavailable", Json::Int(unavailable as i64)),
            ]));
            0
        }
        Err(error) => {
            let _ = print_json(&Json::object([
                ("ok", Json::Bool(false)),
                ("error", Json::from(error)),
            ]));
            1
        }
    }
}

fn launch_redirect(target: &Path, args: &[String]) -> i32 {
    let rewritten = match lifecycle::redirect_launch_args(args, target) {
        Ok(rewritten) => rewritten,
        Err(error) => {
            eprintln!("nx 无法准备定位目标启动参数：{error}");
            return 1;
        }
    };
    let effective_home = target.parent().unwrap_or_else(|| Path::new("."));
    match Command::new(target)
        .args(&rewritten)
        .env("CHATGPTNX_SHOW", "1")
        .env("CHATGPTNX_HOME", effective_home)
        .status()
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            eprintln!("nx 无法启动定位目标：{error}");
            1
        }
    }
}

fn installed_service(root: &Path, exe: &Path) -> Result<Service, String> {
    if exe.parent() == Some(root) {
        nx_desktop::updater::enroll(exe).map_err(|e| e.to_string())?;
    }
    let service = desktop_service(root)?;
    if nx_desktop::updater::installed_path(root).as_deref().ok() == Some(exe) {
        return Ok(service.with_maintenance(
            exe.to_owned(),
            std::sync::Arc::new(nx_desktop::updater::SystemReleaseSource),
        ));
    }
    Ok(service)
}

// This route precedes setup, redirects, legacy imports, crash reporting and all
// persistent services. Accept only the exact arguments issued by our helper.
fn maintenance_start(args: &[String]) -> std::io::Result<i32> {
    use nx_desktop::updater::{recover, Health};
    use std::io::Error;
    let exe = std::env::current_exe()?;
    if let [flag, id] = args {
        if flag == "--nx-recover" {
            recover(&exe, id)?;
            return Ok(0);
        }
    }
    let [flag, token, home, path, pid, created] = args else {
        return Ok(2);
    };
    let root = Path::new(path);
    if flag != "--health-only"
        || home != "--home"
        || !root.is_absolute()
        || exe.parent() != Some(root)
    {
        return Ok(2);
    }
    let health = Health::open(
        root,
        token,
        pid.parse().map_err(Error::other)?,
        created.parse().map_err(Error::other)?,
    )?;
    lifecycle::set_app_user_model_id();
    nx_desktop::shell::set_process_dpi_awareness();
    let mut port = SingleInstance::new();
    let mut clock = lifecycle::SystemRetryClock::default();
    let lifecycle::AcquireOutcome::Acquired { handle, .. } = lifecycle::acquire_single_instance(
        &mut port,
        &mut clock,
        &lifecycle::CliOptions::default(),
    )
    .map_err(|_| Error::other("instance unavailable"))?
    else {
        return Ok(1);
    };
    let host = DynamicWebView2Host::new().with_profile(root.join("_wip/webview2"));
    let mut runtime = WebViewRuntime::new(host, Service::new());
    let result = runtime.start_health(health, || installed_service(root, &exe));
    port.release(handle);
    Ok(result.unwrap_or(1))
}

fn run(args: &[String]) -> i32 {
    let options = match lifecycle::parse_cli(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    if let Some((apply, batch)) = &options.maintenance_helper {
        let result = std::env::current_exe().and_then(|exe| {
            let digest = options.plan_digest.as_deref().unwrap_or_default();
            if *apply {
                nx_desktop::updater::apply_helper(batch, digest, &exe)
                    .map(|outcome| outcome == nx_desktop::updater::Outcome::Installed)
            } else {
                nx_desktop::uninstaller::helper(batch, digest, &exe).map(|()| true)
            }
        });
        return match result {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }
    if options.help {
        println!(
            "nx {PRODUCT_VERSION}\n\
             usage: ChatGPTnx.exe [--once | --uninstall | --home DIR | --bridge-check | --version | --help]"
        );
        return 0;
    }
    if options.version {
        println!("{PRODUCT_VERSION}");
        return 0;
    }
    if options.bridge_check {
        return bridge_check();
    }

    let env = Environment::from_process();
    let root = lifecycle::resolve_root(&options, &env);
    let current_exe = std::env::current_exe().ok();
    if let Some(exe) = current_exe.as_deref() {
        if options.update_ack.is_none() {
            match nx_desktop::updater::startup(exe) {
                Ok(true) => {}
                Ok(false) => return 0,
                Err(_) => {
                    eprintln!("nx 更新恢复未完成，请使用已验证的安装包修复。");
                    return 1;
                }
            }
        } else if exe.parent() != Some(root.as_path()) || options.once || options.uninstall {
            return 2;
        }
    }
    lifecycle::set_app_user_model_id();
    nx_desktop::shell::set_process_dpi_awareness();

    if options.once {
        let mut port = SingleInstance::new();
        let mut clock = lifecycle::SystemRetryClock::default();
        let identity = lifecycle::SystemFileIdentity;
        let outcome = lifecycle::run_once(
            &options,
            &env,
            current_exe.as_deref(),
            &identity,
            &mut port,
            &mut clock,
            || once_status(&root),
        );
        if let Some(target) = outcome.redirect {
            return launch_redirect(&target, args);
        }
        if !outcome.stdout.is_empty() {
            print!("{}", outcome.stdout);
        }
        if !outcome.stderr.is_empty() {
            eprint!("{}", outcome.stderr);
        }
        return outcome.exit_code;
    }

    let identity = lifecycle::SystemFileIdentity;
    let mut location =
        lifecycle::resolve_startup_location(&options, &root, current_exe.as_deref(), &identity);
    let mut route = lifecycle::startup_route(&options, &location, env.chatgptnx_show);
    let mut mode = match &route {
        StartupRoute::Redirect { executable } => return launch_redirect(executable, args),
        StartupRoute::SetupRequired { mode, .. } | StartupRoute::Launch { mode } => mode.clone(),
    };
    let mut port = SingleInstance::new();
    let mut clock = lifecycle::SystemRetryClock::default();
    match lifecycle::acquire_single_instance(&mut port, &mut clock, &options) {
        Ok(lifecycle::AcquireOutcome::Busy { .. }) => {
            let mut tray = Win32TraySignal;
            match lifecycle::handle_duplicate_launch(&root, &options, &mut tray) {
                Ok(outcome) => {
                    if options.uninstall && !outcome.uninstall_written {
                        eprintln!("nx 无法写入卸载请求。");
                        return 1;
                    }
                    0
                }
                Err(error) => {
                    eprintln!("{error}");
                    1
                }
            }
        }
        Ok(lifecycle::AcquireOutcome::Acquired { handle, .. }) => {
            let may_import = matches!(mode, lifecycle::StartupMode::Desktop { .. })
                || matches!(route, StartupRoute::SetupRequired { broken: false, .. });
            if may_import && !options.uninstall && !options.is_internal_mode() {
                let candidates = nx_desktop::legacy_profile::system_candidates(
                    &root,
                    current_exe.as_deref(),
                    options.home.is_none(),
                );
                match nx_desktop::legacy_profile::import(&root, &candidates) {
                    Ok(true) => {
                        location = lifecycle::resolve_startup_location(
                            &options,
                            &root,
                            current_exe.as_deref(),
                            &identity,
                        );
                        route = lifecycle::startup_route(&options, &location, env.chatgptnx_show);
                        mode = options.mode(env.chatgptnx_show);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        eprintln!("nx 无法完成旧数据迁移：{error}");
                        port.release(handle);
                        return 1;
                    }
                }
            }
            if matches!(route, StartupRoute::SetupRequired { .. }) {
                let Some(exe) = current_exe.clone() else {
                    port.release(handle);
                    return 1;
                };
                let host = panel_host(&root);
                let mut runtime = WebViewRuntime::new(host, Service::for_setup(root.clone(), exe));
                let result = runtime.start_for_cli(
                    &WebViewConfig {
                        hidden: false,
                        ..Default::default()
                    },
                    None::<fn(&mut PanelHost) -> std::io::Result<()>>,
                );
                let restart = runtime.restart_path();
                drop(runtime);
                port.release(handle);
                if let Some(exe) = restart {
                    return match restart_setup(&root, &exe) {
                        Ok(()) => 0,
                        Err(_) => 1,
                    };
                }
                if let Err(error) = &result {
                    eprintln!("nx setup panel failed: {error}");
                }
                return result.unwrap_or(1);
            }
            let ack = match &mode {
                lifecycle::StartupMode::UpdateAck { ack, token } => {
                    let result = current_exe
                        .as_deref()
                        .ok_or_else(|| std::io::Error::other("missing executable"))
                        .and_then(|exe| {
                            nx_desktop::updater::Launch::load(exe, ack, token, PRODUCT_VERSION)
                        });
                    match result {
                        Ok(launch) => Some(launch),
                        Err(error) => {
                            eprintln!("{error}");
                            port.release(handle);
                            return 1;
                        }
                    }
                }
                lifecycle::StartupMode::Uninstall => {
                    let result = current_exe
                        .as_deref()
                        .ok_or_else(|| std::io::Error::other("missing executable"))
                        .and_then(|exe| nx_desktop::uninstaller::confirm_and_prepare(exe, &root));
                    port.release(handle);
                    return match result {
                        Ok(()) => 0,
                        Err(error) => {
                            eprintln!("{error}");
                            1
                        }
                    };
                }
                _ => None,
            };
            let Some(exe) = current_exe else {
                port.release(handle);
                return 1;
            };
            let service = match installed_service(&root, &exe) {
                Ok(service) => service,
                Err(error) => {
                    eprintln!("{error}");
                    port.release(handle);
                    return 1;
                }
            };

            let host = panel_host(&root);
            let mut runtime = WebViewRuntime::new(host, service);
            let config = WebViewConfig {
                hidden: !matches!(mode, lifecycle::StartupMode::Desktop { show: true }),
                ..WebViewConfig::default()
            };
            let error = match runtime.start_for_cli(
                &config,
                Some(move |host: &mut PanelHost| {
                    if let Some(launch) = ack {
                        launch.acknowledge(host)?;
                    } else if host.healthy_panel(None).is_some() {
                        let _ = nx_desktop::updater::cold_ready(&exe);
                    }
                    #[cfg(windows)]
                    setup_ready::signal();
                    Ok(())
                }),
            ) {
                Ok(exit_code) => {
                    port.release(handle);
                    if exit_code != 0 {
                        Failure::Shutdown.record();
                    }
                    return exit_code;
                }
                Err(error) => {
                    Failure::runtime(error.code).record();
                    error
                }
            };
            let _ = print_json(&Json::object([
                ("ok", Json::Bool(false)),
                ("error", Json::from(error.code)),
                ("detail", Json::from(error.detail)),
                ("mode", Json::from(mode.name())),
                ("root", Json::from(root.to_string_lossy().to_string())),
                ("setup_required", Json::Bool(location.setup_required())),
                (
                    "starts_remote_control",
                    Json::Bool(mode.starts_remote_control()),
                ),
            ]));
            if error.code == "webview2_unavailable"
                && matches!(mode, lifecycle::StartupMode::Desktop { .. })
            {
                match desktop_service(&root) {
                    Ok(mut service) => {
                        let uninstall = root.join("_data").join(lifecycle::UNINSTALL_REQUEST);
                        service.run_background_until(|| uninstall.exists());
                    }
                    Err(error) => eprintln!("{error}"),
                }
            }
            port.release(handle);
            1
        }
        Err(code) => {
            eprintln!("nx 无法创建单实例锁（错误 {code}）。");
            1
        }
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .first()
        .is_some_and(|s| matches!(s.as_str(), "--health-only" | "--nx-recover"))
    {
        return std::process::ExitCode::from(maintenance_start(&args).unwrap_or(1) as u8);
    }
    crash_trace::install();
    #[cfg(windows)]
    if args
        .first()
        .is_some_and(|arg| arg == "--elevated-input-helper")
    {
        let result = nx_win::in_process::input::elevation::run_helper(&args[1..]);
        return std::process::ExitCode::from(u8::from(result.is_err()));
    }
    let code = run(&args);
    if code != 0 {
        Failure::NonzeroExit.record();
    }
    std::process::ExitCode::from(code as u8)
}

// Commit the redirect only after the new panel completes its bridge handshake.
fn restart_setup(root: &Path, exe: &Path) -> std::io::Result<()> {
    let target = exe
        .parent()
        .ok_or_else(|| std::io::Error::other("invalid executable"))?;
    if target == root {
        return Command::new(exe).spawn().map(|_| ());
    }
    #[cfg(windows)]
    setup_ready::launch(exe)?;
    #[cfg(not(windows))]
    Command::new(exe).spawn()?;
    let data = Json::object([("moved_to", target.to_string_lossy().to_string().into())])
        .to_bytes()
        .map_err(std::io::Error::other)?;
    nx_vault::atomic::atomic_replace(&root.join(lifecycle::LOCATION_MARKER), &data, false)
        .map_err(std::io::Error::other)
}
#[cfg(windows)]
mod setup_ready {
    use super::*;
    use std::io;
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(sa: usize, manual: i32, initial: i32, name: *const u16) -> usize;
        fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> usize;
        fn SetEvent(h: usize) -> i32;
        fn WaitForSingleObject(h: usize, ms: u32) -> u32;
        fn CloseHandle(h: usize) -> i32;
    }
    struct Event(usize);
    impl Drop for Event {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    fn name(id: u32) -> Vec<u16> {
        format!("Local\\ChatGPTnx-Setup-{id}")
            .encode_utf16()
            .chain([0])
            .collect()
    }
    pub fn signal() {
        if std::env::var_os("NX_SETUP_CHILD").is_none() {
            return;
        }
        // The named event belongs to this process ID. The creator may not yet
        // have returned from CreateProcess, so tolerate a short scheduling race.
        for _ in 0..20 {
            let h = unsafe { OpenEventW(2, 0, name(std::process::id()).as_ptr()) };
            if h != 0 {
                let event = Event(h);
                unsafe {
                    SetEvent(event.0);
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    pub fn launch(exe: &Path) -> io::Result<()> {
        let mut child = Command::new(exe).env("NX_SETUP_CHILD", "1").spawn()?;
        let h = unsafe { CreateEventW(0, 1, 0, name(child.id()).as_ptr()) };
        if h == 0 {
            return Err(io::Error::last_os_error());
        }
        let event = Event(h);
        for _ in 0..250 {
            if child.try_wait()?.is_some() {
                break;
            }
            if unsafe { WaitForSingleObject(event.0, 100) } == 0 {
                return Ok(());
            }
        }
        Err(io::Error::other("setup handshake failed"))
    }
}
