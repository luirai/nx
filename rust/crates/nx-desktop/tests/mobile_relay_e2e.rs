use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::{Duration, Instant};

use nx_desktop::mobile_http::{handle, Desktop, Direct, Mobile, Mode, Request, Response};
use nx_desktop::mobile_ws::{send, Frames, Listener};
use nx_vault::json::Json;

// Simulated routed Wi-Fi requests only. All real sockets still use loopback.
const ORIGIN: &str = "http://183.172.20.233:8767";
const HOST: &str = "183.172.20.233:8767";

#[derive(Default)]
struct FixtureDesktop {
    pool: usize,
    retained: bool,
    aged: bool,
    alias: Option<fn(usize) -> String>,
    staggered_providers: Option<Json>,
    writes: usize,
    resume: bool,
    auto_relay: bool,
    notifications: bool,
    mismatch: bool,
    provider_refreshes: usize,
    inbox: Option<std::path::PathBuf>,
}
const LEDGER: &str = "/v2/ledger/query";
const QUERY: &str = r#"{"schema":1,"start":"2026-12-01","endExcl":"2027-01-01","zone":"Asia/Shanghai","cursor":null,"page":null,"limit":100}"#;

impl Desktop for FixtureDesktop {
    fn ledger(&mut self) -> Option<std::sync::Arc<nx_desktop::service::mobile_ledger::Usage>> {
        Some(Default::default())
    }
    fn file_inbox(&self) -> Option<std::path::PathBuf> {
        self.inbox.clone()
    }
    fn snapshot(&mut self) -> Json {
        if self.pool > 0 {
            let accounts = (0..self.pool)
                .map(|i| {
                    let age = if self.aged {
                        900 + 2 * (self.pool - 1 - i) as i64
                    } else if self.staggered_providers.is_some() {
                        2 * (self.pool - 1 - i) as i64
                    } else {
                        0
                    };
                    Json::object([
                        ("email", format!("person{i}@example.invalid").into()),
                        ("quota_retained", self.retained.into()),
                        (
                            "alias",
                            if let Some(alias) = self.alias {
                                alias(i)
                            } else if self.aged {
                                format!("{}{:03}", "长".repeat(21), i)
                            } else {
                                format!("Sensitive customer {i}")
                            }
                            .into(),
                        ),
                        ("token", "fixture-secret".into()),
                        ("plan", "plus".into()),
                        ("fetched_at", (1_798_042_200 - age).into()),
                        (
                            "windows",
                            Json::Array(
                                [300, 10080]
                                    .map(|minutes| {
                                        Json::object([
                                            ("duration_mins", minutes.into()),
                                            ("used", Json::Float(12.3)),
                                            ("resets_at", (1_798_042_200 + minutes * 60).into()),
                                        ])
                                    })
                                    .into(),
                            ),
                        ),
                    ])
                })
                .collect();
            return Json::object([
                ("current", "person0@example.invalid".into()),
                ("next", "person1@example.invalid".into()),
                ("autoNext", "person1@example.invalid".into()),
                (
                    "provider_accounts",
                    self.staggered_providers.clone().unwrap_or_default(),
                ),
                ("accounts", Json::Array(accounts)),
            ]);
        }
        Json::parse(&format!(
            r#"{{"current":"alpha@example.invalid","accounts":[{{"email":"alpha@example.invalid","alias":"private@example.invalid","plan":"plus","windows":[{{"duration_mins":300,"used":20,"resets_at":1000}}]}},{{"email":"beta@example.invalid"}}],"settings":{{"task_continuation":{},"auto_relay":{}}},"syncNotifications":{}}}"#,
            self.resume, self.auto_relay, self.notifications
        )).unwrap()
    }
    fn switch(&mut self, email: &str) -> Json {
        assert_eq!(email, "beta@example.invalid");
        self.writes += 1;
        Json::parse(r#"{"ok":true,"accepted":true}"#).unwrap()
    }
    fn refresh_provider(&mut self, id: &str) -> Json {
        assert_eq!(id, "0123456789abcdef0123456789abcdef");
        self.provider_refreshes += 1;
        Json::object([("ok", true.into())])
    }
    fn set_resume(&mut self, enabled: bool) -> Option<bool> {
        if !self.mismatch {
            self.resume = enabled;
        }
        Some(self.resume)
    }
    fn set_auto_relay(&mut self, enabled: bool) -> Option<bool> {
        if !self.mismatch {
            self.auto_relay = enabled;
        }
        Some(self.auto_relay)
    }
    fn set_notifications(&mut self, enabled: bool) -> Option<bool> {
        if !self.mismatch {
            self.notifications = enabled;
        }
        Some(self.notifications)
    }
}

mod service_regressions {
    use super::*;
    use nx_desktop::ports::{
        FakeClock, FakeFiles, FakeHttp, FakeOrcaRead, FakeProcess, FakeUi, HttpResponse, Ports,
    };
    use nx_desktop::relay_client::{encode, Client, Counters, Rejected, Slot, Wire};
    use nx_desktop::service::Service;
    use nx_desktop::vault_store::Store;
    use nx_desktop::webview_host::{DynamicWebView2Host, WebViewConfig, WebViewHost};
    use std::collections::VecDeque;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(name: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("nx-mobile-{name}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(fs::canonicalize(&path).unwrap())
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fake_ports(http: FakeHttp) -> Ports {
        Ports {
            clock: Box::new(FakeClock::new(1_700_000_000)),
            files: Box::new(FakeFiles::new()),
            process: Box::new(FakeProcess::new(false)),
            http: Box::new(http),
            orca: Box::new(FakeOrcaRead::new()),
            ui: Box::new(FakeUi::new()),
        }
    }

    fn remote(service: &mut Service, action: &str, payload: Json) -> Json {
        service
            .dispatch("remote_connection", &[Json::from(action), payload])
            .unwrap()
    }

    #[test]
    fn desktop_toggles_survive_restart_without_changing_app_permissions() {
        let dir = TestDir::new("desktop-controls");
        let store = Store::new(dir.path().join("root"), dir.path().join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let path = store.data_dir().join("remote-continuity.json");
        let mut settings = Json::parse(r#"{"notifications":false,"notificationApps":["Example"],"tray":true,"trayApps":["Editor"],"elevated":false,"elevationConfirmed":false}"#).unwrap();
        fs::write(&path, settings.to_bytes().unwrap()).unwrap();
        settings.remove("elevated");
        settings.remove("elevationConfirmed");
        for enabled in [true, false] {
            let service =
                || Service::with_ports(fake_ports(FakeHttp::new())).with_store(store.clone());
            let mut host = service();
            assert_eq!(host.set_auto_relay(enabled), Some(enabled));
            assert_eq!(host.set_notifications(enabled), Some(enabled));
            settings.set("notifications", enabled.into());
            settings.set("trayConfigured", true.into());
            assert_eq!(
                Json::parse_bytes(&fs::read(&path).unwrap()).unwrap(),
                settings
            );
            let status = service().snapshot();
            assert_eq!(
                status.get("settings").unwrap().bool_at("auto_relay"),
                Some(enabled)
            );
            assert_eq!(status.bool_at("syncNotifications"), Some(enabled));
        }
    }

    #[test]
    fn test_relay_action_reports_steps_or_structured_error() {
        let http = FakeHttp::new();
        let mut service = Service::with_ports(fake_ports(http.clone()));
        let empty = remote(
            &mut service,
            "test-relay",
            Json::parse(r#"{"relay_url":"   "}"#).unwrap(),
        );
        assert_eq!(empty.str_at("error"), Some("请先配置自建中继地址"));
        assert_ne!(empty.str_at("error"), Some("unknown_remote_action"));
        let invalid = remote(
            &mut service,
            "test-relay",
            Json::parse(r#"{"relay_url":"http://relay.example.invalid"}"#).unwrap(),
        );
        assert_eq!(invalid.str_at("error"), Some("请检查 HTTPS 来源及电脑凭据"));
        assert!(http.requests().is_empty());

        http.push_response(HttpResponse {
            status: 101,
            headers: Vec::new(),
            body: b"ready".to_vec(),
        });
        let result = remote(
            &mut service,
            "test-relay",
            Json::parse(r#"{"relay_url":"https://relay.example.invalid/"}"#).unwrap(),
        );
        assert_eq!(result.str_at("error"), None);
        let steps = result.get("steps").unwrap().as_array().unwrap();
        let steps: Vec<&str> = steps.iter().filter_map(Json::as_str).collect();
        assert_eq!(steps[0], "公网连接正常");
        assert_eq!(steps[1], "证书有效");
        assert_eq!(steps[2], "WSS 正常");
        assert!(steps.contains(&"电脑待登记"));
        let requests = http.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].url, "wss://relay.example.invalid/_relay/host");

        http.push_response(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        });
        let unhealthy = remote(
            &mut service,
            "test-relay",
            Json::parse(r#"{"relay_url":"https://relay.example.invalid"}"#).unwrap(),
        );
        assert_eq!(unhealthy.str_at("error"), Some("检查 WSS 转发与子协议"));
        let down = remote(
            &mut service,
            "test-relay",
            Json::parse(r#"{"relay_url":"https://relay.example.invalid"}"#).unwrap(),
        );
        assert_eq!(down.str_at("error"), Some("检查公网地址、DNS 与端口"));

        let configured = remote(
            &mut service,
            "configure-relay",
            Json::parse(r#"{"relay_url":"https://relay.example.invalid"}"#).unwrap(),
        );
        assert!(configured
            .str_at("registration")
            .is_some_and(|value| !value.is_empty()));
        http.push_response(HttpResponse {
            status: 101,
            headers: Vec::new(),
            body: b"ready".to_vec(),
        });
        let registered = remote(
            &mut service,
            "test-relay",
            Json::parse(r#"{"relay_url":"https://relay.example.invalid"}"#).unwrap(),
        );
        let steps = registered.get("steps").unwrap().as_array().unwrap();
        assert!(steps
            .iter()
            .filter_map(Json::as_str)
            .any(|step| step == "已登记"));
    }

    #[cfg(windows)]
    #[test]
    fn registered_legacy_relay_survives_upgrade_but_not_explicit_clear() {
        use nx_desktop::relay_client::{
            identity_path, load_identity, save_identity, RelayIdentity,
        };
        let dir = TestDir::new("upgrade");
        let store = Store::new(dir.path().join("root"), dir.path().join("codex")).unwrap();
        let root = store.data_dir();
        let old = root.join("remote/v2");
        let origin = "https://relay.example.invalid";
        let id = RelayIdentity::generate(origin).unwrap();
        save_identity(&old, &id).unwrap();
        fs::rename(identity_path(&old, origin), old.join("relay.dat")).unwrap();
        fs::write(
            old.join("devices.json"),
            br#"{"enabled":true,"relay_url":"https://relay.example.invalid"}"#,
        )
        .unwrap();
        fs::write(root.join("mobile.json"), br#"{"enabled":false}"#).unwrap();
        assert!(load_identity(root, "https://wrong.example.invalid").is_none());
        let mut service = Service::new().with_store(store.clone());
        let status = remote(&mut service, "status", Json::Null);
        assert_eq!(status.bool_at("enabled"), Some(false));
        assert_eq!(status.bool_at("using_default"), Some(true));
        assert!(status.str_at("registration") == Some(id.registration().as_str()));
        assert!(!identity_path(root, origin).exists());
        remote(
            &mut service,
            "configure-relay",
            Json::parse(r#"{"relay_url":""}"#).unwrap(),
        );
        fs::write(
            root.join("mobile.json"),
            br#"{"enabled":false,"relay_url":""}"#,
        )
        .unwrap();
        let mut next = Service::new().with_store(store.clone());
        assert_eq!(
            remote(&mut next, "status", Json::Null).str_at("relay_url"),
            Some("")
        );
        let reset = remote(
            &mut next,
            "configure-relay",
            Json::parse(r#"{"profile":"default"}"#).unwrap(),
        );
        assert_eq!(reset.str_at("relay_url"), Some(origin));
        remote(
            &mut next,
            "clear",
            Json::parse(r#"{"mode":"wifi"}"#).unwrap(),
        );
        let mut restarted = Service::new().with_store(store.clone());
        assert_eq!(
            remote(&mut restarted, "status", Json::Null).str_at("preferred_mode"),
            Some("wifi")
        );
        fs::write(identity_path(root, origin), b"damaged").unwrap();
        assert!(load_identity(root, origin).is_none());
        assert!(save_identity(root, &id).is_err());
    }

    #[test]
    fn configure_relay_returns_real_registration_status() {
        let mut service = Service::new();
        let configured = remote(
            &mut service,
            "configure-relay",
            Json::parse(r#"{"relay_url":"https://relay.example.invalid/"}"#).unwrap(),
        );
        assert_eq!(
            configured.str_at("relay_url"),
            Some("https://relay.example.invalid")
        );
        let registration = configured
            .str_at("registration")
            .expect("configure-relay must return registration status");
        assert!(!registration.is_empty());
        let document = Json::parse(registration).unwrap();
        let entries = document.as_object().unwrap();
        assert_eq!(entries.len(), 1);
        let (host, digest) = &entries[0];
        assert_eq!(nx_vault::base64::decode_url(host).unwrap().len(), 16);
        assert_eq!(
            nx_vault::base64::decode_url(digest.as_str().unwrap())
                .unwrap()
                .len(),
            32
        );
        let status = remote(&mut service, "status", Json::Null);
        assert_eq!(status.str_at("registration"), Some(registration));
        let again = remote(
            &mut service,
            "configure-relay",
            Json::parse(r#"{"relay_url":"https://relay.example.invalid"}"#).unwrap(),
        );
        assert_eq!(again.str_at("registration"), Some(registration));
        let reset = remote(
            &mut service,
            "configure-relay",
            Json::parse(r#"{"relay_url":""}"#).unwrap(),
        );
        assert_eq!(reset.str_at("relay_url"), Some(""));
        assert_eq!(reset.str_at("registration"), Some(""));

        #[cfg(windows)]
        {
            let dir = TestDir::new("relay-registration");
            let store = Store::new(dir.path().join("root"), dir.path().join("codex")).unwrap();
            store.ensure_layout().unwrap();
            let mut first = Service::new().with_store(store.clone());
            let result = remote(
                &mut first,
                "configure-relay",
                Json::parse(r#"{"relay_url":"https://relay.example.invalid"}"#).unwrap(),
            );
            let expected = result.str_at("registration").unwrap().to_owned();
            assert!(!expected.is_empty());
            let mut second = Service::new().with_store(store);
            let status = remote(&mut second, "status", Json::Null);
            assert_eq!(
                status.str_at("relay_url"),
                Some("https://relay.example.invalid")
            );
            assert_eq!(status.str_at("registration"), Some(expected.as_str()));
        }
    }

    #[test]
    fn background_timer_services_listener_when_webview_is_unavailable() {
        let listener = Listener::bind(
            Mode::Private,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            Ipv4Addr::LOCALHOST,
            32,
            "",
        )
        .unwrap();
        let addr = listener.addr().unwrap();
        std::thread::scope(|scope| {
            let (stop, stopped) = std::sync::mpsc::channel::<()>();
            scope.spawn(move || {
                let mut host =
                    DynamicWebView2Host::with_loader_name("nx-missing-webview2-test.dll");
                let error = host.create(&WebViewConfig::default()).unwrap_err();
                assert_eq!(error.code, "webview2_unavailable");
                // A store-backed service also restores the host's Wi-Fi listener.
                let mut service = Service::new();
                let result = remote(&mut service, "enter", Json::Null);
                assert_eq!(result.bool_at("enabled"), Some(true));
                service.attach_mobile_listener(listener).unwrap();
                service.run_background_until(|| {
                    stopped.try_recv() != Err(std::sync::mpsc::TryRecvError::Empty)
                });
            });
            let mut client = TcpStream::connect(addr).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write!(
                client,
                "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                addr.port()
            )
            .unwrap();
            let mut reader = std::io::BufReader::new(client);
            let mut status = String::new();
            std::io::BufRead::read_line(&mut reader, &mut status).unwrap();
            assert!(
                status.starts_with("HTTP/1.1 200 ") || status.starts_with("HTTP/1.1 403 "),
                "unexpected listener response: {status}"
            );
            stop.send(()).unwrap();
        });
    }

    struct MemoryCounters;
    impl Counters for MemoryCounters {
        fn advance(&mut self, _slot: &str, _seq: u64) -> Result<(), Rejected> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct CaptureWire {
        incoming: VecDeque<Json>,
        sent: Vec<Json>,
    }
    impl Wire for CaptureWire {
        fn send(&mut self, record: &Json) -> std::io::Result<()> {
            self.sent.push(record.clone());
            Ok(())
        }
        fn recv(&mut self) -> std::io::Result<Option<Json>> {
            Ok(self.incoming.pop_front())
        }
    }

    #[test]
    fn duplicate_ready_cannot_reset_a_live_relay_epoch() {
        let mut client = Client::new(
            "https://relay.example.invalid".into(),
            encode(&[11; 16]),
            MemoryCounters,
        );
        let ready = Json::Array(vec![Json::from("ready"), Json::from(encode(&[9; 16]))]);
        client.ready(&ready).unwrap();
        assert!(client.ready(&ready).is_err());
        assert!(client.is_ready());
    }

    #[test]
    fn identity_changed_revokes_active_relay_control() {
        const ORIGIN: &str = "https://relay.example.invalid";
        let host = encode(&[11; 16]);
        let name = encode(&[31; 16]);
        let mut state = appliance();
        let mut wire = CaptureWire::default();
        wire.incoming.push_back(Json::Array(vec![
            Json::from("ready"),
            Json::from(encode(&[9; 16])),
        ]));
        let mut client = Client::new(ORIGIN.into(), host.clone(), MemoryCounters);
        client.authenticate(&mut wire, &encode(&[22; 32])).unwrap();
        client.unlocked(true);
        let slots = || Slot::new(ORIGIN, &host, &name, [42; 32], [53; 32]).unwrap();
        client.bind(slots(), 120).unwrap();
        let phone = slots();
        let payload = |data: Json| Json::Array(vec![data, Json::Null, Json::Null]);
        let ticket = state
            .issue(Mode::Relay, ORIGIN, Some(name.clone()), 100)
            .unwrap();
        let boxed = phone
            .seal_request(
                "/v2/pair",
                1,
                [1; 16],
                &payload(Json::object([("ticket", Json::from(ticket))])),
            )
            .unwrap();
        wire.incoming.push_back(Json::Array(vec![
            Json::from("http"),
            Json::Int(1),
            Json::from(name.as_str()),
            Json::from("v2/pair"),
            Json::from(""),
            Json::from(boxed),
            Json::from("test-agent"),
        ]));
        let mut desktop = FixtureDesktop::default();
        assert!(client
            .service_one(&mut wire, &mut state, &mut desktop, 101)
            .unwrap());
        let first = wire.sent.last().unwrap().as_array().unwrap().to_vec();
        assert_eq!(first.get(2).and_then(Json::as_i64), Some(202));
        let proof = phone
            .open_response(
                "/v2/pair",
                1,
                [1; 16],
                202,
                first.get(3).and_then(Json::as_str).unwrap(),
            )
            .unwrap();
        assert!(state.decide(proof.str_at("id").unwrap(), true, true, 102));
        let boxed = phone
            .seal_request("/v2/pair", 2, [2; 16], &payload(proof))
            .unwrap();
        wire.incoming.push_back(Json::Array(vec![
            Json::from("http"),
            Json::Int(2),
            Json::from(name.as_str()),
            Json::from("v2/pair"),
            Json::from(""),
            Json::from(boxed),
            Json::from("test-agent"),
        ]));
        assert!(client
            .service_one(&mut wire, &mut state, &mut desktop, 103)
            .unwrap());
        let paired = wire.sent.last().unwrap().as_array().unwrap().to_vec();
        assert_eq!(paired.get(2).and_then(Json::as_i64), Some(200));
        let cookie = paired.get(4).and_then(Json::as_str).unwrap().to_owned();
        wire.incoming.push_back(Json::Array(vec![
            Json::from("open"),
            Json::Int(3),
            Json::from(name.as_str()),
            Json::from("v2/control"),
            Json::from(cookie.as_str()),
            Json::Null,
        ]));
        assert!(client
            .service_one(&mut wire, &mut state, &mut desktop, 104)
            .unwrap());
        let opened = wire.sent.last().unwrap().as_array().unwrap().to_vec();
        assert_eq!(opened.first().and_then(Json::as_str), Some("data"));

        let sent_before = wire.sent.len();
        let epoch = state.epoch();
        client.identity_changed(&mut state);
        assert_ne!(state.epoch(), epoch);
        wire.incoming
            .push_back(Json::Array(vec![Json::from("bound"), Json::Null]));
        assert!(client
            .service_one(&mut wire, &mut state, &mut desktop, 105)
            .unwrap());
        assert_eq!(wire.sent.len(), sent_before + 2);
        let terminal = wire.sent[sent_before].as_array().unwrap();
        assert_eq!(terminal.first().and_then(Json::as_str), Some("data"));
        assert_eq!(terminal.get(1).and_then(Json::as_i64), Some(3));
        let stale = wire.sent.last().unwrap().as_array().unwrap();
        assert_eq!(stale.first().and_then(Json::as_str), Some("close"));
        assert_eq!(stale.get(1).and_then(Json::as_i64), Some(3));
    }
}
fn data(response: &Response) -> Json {
    Json::parse_bytes(&response.body).unwrap()
}
fn appliance() -> Mobile {
    let mut state = Mobile::new([77; 32]);
    state.enabled = true;
    state
}

#[test]
fn service_routes_management_actions_through_bridge_dispatch() {
    let mut service = nx_desktop::service::Service::new();
    let mut action = |name, data| {
        service
            .dispatch("remote_connection", &[Json::from(name), data])
            .unwrap()
    };
    assert_eq!(action("status", Json::Null).bool_at("enabled"), Some(false));
    assert_eq!(action("enter", Json::Null).bool_at("enabled"), Some(true));
    assert_eq!(action("recheck", Json::Null).bool_at("enabled"), Some(true));
    assert_eq!(
        action("pair", Json::parse(r#"{"mode":"relay"}"#).unwrap()).str_at("error"),
        Some("route_unavailable")
    );
    for name in ["close", "clear", "stop"] {
        assert_eq!(action(name, Json::Null).str_at("error"), Some(""));
    }
    for name in ["rename", "revoke", "allow", "deny"] {
        assert!(action(name, Json::Null)
            .str_at("error")
            .is_some_and(|error| !error.is_empty()));
    }
    let url = Json::parse(r#"{"relay_url":"https://relay.example.invalid"}"#).unwrap();
    assert_eq!(
        action("configure-relay", url).str_at("relay_url"),
        Some("https://relay.example.invalid")
    );
    assert!(action("configure-private", Json::Null)
        .get("private")
        .unwrap()
        .is_null());
    assert_eq!(action("toggle", Json::Null).bool_at("enabled"), Some(false));
}
fn request(state: &mut Mobile, desktop: &mut FixtureDesktop, raw: &str, now: u64) -> Response {
    match Request::read(&mut raw.as_bytes()) {
        Ok(packet) => handle(
            state,
            desktop,
            &packet,
            Direct {
                mode: Mode::Wifi,
                origin: ORIGIN,
                peer: "59.66.33.39",
            },
            now,
        ),
        Err(code) => Response::error(code),
    }
}
fn get(path: &str, headers: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: {HOST}\r\n{headers}\r\n")
}
fn post(path: &str, headers: &str, json: &str) -> String {
    format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {ORIGIN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{headers}\r\n{json}", json.len())
}
fn cookie(response: &Response, mode: Mode) -> String {
    let mut output = Vec::new();
    response.write(&mut output, mode).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("Cache-Control: no-store"));
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix("Set-Cookie: "))
        .unwrap();
    assert!(value.contains("Path=/v2; HttpOnly; SameSite=Strict; Max-Age=34560000"));
    format!("Cookie: {}\r\n", value.split(';').next().unwrap())
}
#[test]
fn pairing_prefers_platform_markers_over_android_compatibility() {
    for (ua, expected) in [
        ("Android 12 Huawei OpenHarmony", "鸿蒙手机"),
        ("Android HuaweiBrowser ArkWeb/4", "鸿蒙手机"),
        ("Android HUAWEI", "华为手机"),
        ("Android 14", "安卓手机"),
        ("unknown", "手机"),
    ] {
        let mut state = appliance();
        let ticket = state.issue(Mode::Wifi, ORIGIN, None, 100).unwrap();
        let first = request(
            &mut state,
            &mut FixtureDesktop::default(),
            &post(
                "/v2/pair",
                &format!("User-Agent: {ua}\r\n"),
                &format!(r#"{{"ticket":"{ticket}"}}"#),
            ),
            101,
        );
        assert_eq!(first.code, 202);
        let pending = state.pending(102);
        assert_eq!(pending.as_array().unwrap()[0].str_at("ua"), Some(expected));
        assert_eq!(pending.as_array().unwrap()[0].str_at("mode"), Some("wifi"));
    }
}

fn pair(state: &mut Mobile, desktop: &mut FixtureDesktop) -> (String, String) {
    pair_with_permission(state, desktop, true)
}

fn pair_with_permission(
    state: &mut Mobile,
    desktop: &mut FixtureDesktop,
    write: bool,
) -> (String, String) {
    let ticket = state.issue(Mode::Wifi, ORIGIN, None, 100).unwrap();
    let first = request(
        state,
        desktop,
        &post("/v2/pair", "", &format!(r#"{{"ticket":"{ticket}"}}"#)),
        101,
    );
    assert_eq!(first.code, 202);
    let proof = data(&first);
    assert_eq!(proof.as_object().unwrap().len(), 2);
    let poll = post("/v2/pair", "", &proof.to_compact().unwrap());
    let pending = request(state, desktop, &poll, 102);
    assert_eq!(pending.code, 202);
    assert_eq!(data(&pending).as_object().unwrap().len(), 1);
    assert!(state.decide(proof.str_at("id").unwrap(), true, write, 103));
    let paired = request(state, desktop, &poll, 104);
    assert_eq!(paired.code, 200);
    assert_eq!(paired.body, br#"{"ok":true}"#);
    let cookie = cookie(&paired, Mode::Wifi);
    let session = request(state, desktop, &get("/v2/session", &cookie), 105);
    assert_eq!(session.code, 200);
    let session = data(&session);
    assert_eq!(session.as_object().unwrap().len(), 10);
    assert!(session.str_at("sourceRef").is_some());
    for flag in ["ledgerV1", "relayPreviewV1"] {
        assert_eq!(
            session.get("capabilities").unwrap().bool_at(flag),
            Some(true)
        );
    }
    assert_eq!(session.str_at("route"), Some("wifi"));
    assert_eq!(session.bool_at("write"), Some(write));
    let devices = state.devices(105);
    let device = &devices.as_array().unwrap()[0];
    assert_eq!(device.bool_at("write"), Some(write));
    assert_eq!(device.bool_at("ledger"), Some(true));
    (cookie, session.str_at("csrf").unwrap().to_owned())
}

#[test]
fn ledger_readonly_grant_requires_csrf_and_never_grants_writes() {
    let mut state = appliance();
    let mut desktop = FixtureDesktop::default();
    let (cookie, csrf) = pair_with_permission(&mut state, &mut desktop, false);
    let auth = format!("{cookie}X-NX-CSRF: {csrf}\r\n");
    let mut call = |raw: String| request(&mut state, &mut desktop, &raw, 106);
    for headers in ["", &cookie, &format!("{cookie}X-NX-CSRF: wrong\r\n")] {
        assert_eq!(call(post(LEDGER, headers, QUERY)).code, 403);
    }
    assert_eq!(call(get(LEDGER, &cookie)).code, 405);
    assert_eq!(
        call(post(LEDGER, &auth, QUERY).replace(ORIGIN, "https://invalid.test")).code,
        403
    );
    assert_eq!(
        call(post("/v2/resume/toggle", &auth, r#"{"enabled":true}"#)).code,
        403
    );
    let status = data(&call(get("/v2/status", &cookie)));
    let page = call(post(LEDGER, &auth, QUERY));
    assert_eq!(page.code, 200);
    assert_eq!(data(&page).str_at("sourceRef"), status.str_at("sourceRef"));
    assert_eq!(data(&page).str_at("dataset"), status.str_at("dataset"));
    assert_eq!(
        call(post(
            LEDGER,
            &auth,
            &QUERY.replacen("null", r#""expired""#, 1)
        ))
        .code,
        409
    );
    assert_eq!(desktop.writes, 0);
    assert!(!desktop.resume);
}

#[test]
fn readonly_status_never_includes_free_form_account_names() {
    let mut state = appliance();
    let mut desktop = FixtureDesktop {
        pool: 2,
        ..Default::default()
    };
    let (cookie, _) = pair_with_permission(&mut state, &mut desktop, false);
    let raw = get("/v2/status", &cookie);
    let first = request(&mut state, &mut desktop, &raw, 106);
    assert_eq!(first.code, 200);
    let text = std::str::from_utf8(&first.body).unwrap();
    assert!(!text.contains("Sensitive customer") && !text.contains("example.invalid"));
    let status = data(&first);
    let rows = status.get("accounts").unwrap().as_array().unwrap();
    assert_ne!(rows[0].str_at("name"), rows[1].str_at("name"));
    assert_eq!(
        rows[0].str_at("name"),
        status.get("current").unwrap().str_at("name")
    );
    let again = data(&request(&mut state, &mut desktop, &raw, 107));
    assert_eq!(
        rows[0].str_at("name"),
        again.get("current").unwrap().str_at("name")
    );
}

#[test]
fn http_pair_status_revision_and_write_routes() {
    let mut state = appliance();
    let mut desktop = FixtureDesktop::default();
    let (cookie, csrf) = pair(&mut state, &mut desktop);
    let route = get("/v2/status", &cookie);
    let first = request(&mut state, &mut desktop, &route, 106);
    assert_eq!(first.code, 200);
    let printable = std::str::from_utf8(&first.body).unwrap();
    assert!(!printable.contains("example.invalid"));
    let status = data(&first);
    assert_eq!(status.as_object().unwrap().len(), 23);
    assert!(status
        .str_at("hostInstanceId")
        .is_some_and(|v| !v.is_empty()));
    assert_eq!(
        status.get("desktopControls"),
        Some(&Json::object([
            ("autoRelay", false.into()),
            ("notifications", false.into())
        ]))
    );
    assert_eq!(status.get("provider_accounts"), Some(&Json::Array(vec![])));
    assert_eq!(status.get("provider_savings"), Some(&Json::Null));
    let revision = status.int_at("revision").unwrap();
    assert_eq!(
        data(&request(&mut state, &mut desktop, &route, 110)).int_at("revision"),
        Some(revision)
    );
    let accounts = status.get("accounts").unwrap().as_array().unwrap();
    let id = accounts[1].str_at("id").unwrap();
    assert_eq!(id.len(), 16);
    let auth = format!("{cookie}X-NX-CSRF: {csrf}\r\n");
    let refresh_path = "/v2/providers/refresh";
    let refresh_body = r#"{"providerId":"0123456789abcdef0123456789abcdef"}"#;
    let unauthorized = post(refresh_path, &cookie, refresh_body);
    assert_eq!(
        request(&mut state, &mut desktop, &unauthorized, 110).code,
        403
    );
    let invalid = post(refresh_path, &auth, r#"{"providerId":"wrong"}"#);
    assert_eq!(request(&mut state, &mut desktop, &invalid, 110).code, 400);
    assert_eq!(desktop.provider_refreshes, 0);
    let refresh = post(refresh_path, &auth, refresh_body);
    assert_eq!(
        data(&request(&mut state, &mut desktop, &refresh, 110)).bool_at("ok"),
        Some(true)
    );
    assert_eq!(desktop.provider_refreshes, 1);
    let switch = |revision, request_id| {
        post(
            "/v2/accounts/switch",
            &auth,
            &format!(r#"{{"id":"{id}","revision":{revision},"requestId":"{request_id}"}}"#),
        )
    };
    assert_eq!(
        request(
            &mut state,
            &mut desktop,
            &switch(revision ^ 1, "stale-rev"),
            111
        )
        .code,
        409
    );
    let switched = request(
        &mut state,
        &mut desktop,
        &switch(revision, "first-switch"),
        112,
    );
    assert_eq!(switched.code, 200);
    assert_eq!(data(&switched).bool_at("accepted"), Some(true));
    let toggle = post("/v2/resume/toggle", &auth, r#"{"enabled":true}"#);
    assert_eq!(
        request(&mut state, &mut desktop, &toggle, 113).body,
        br#"{"ok":true,"enabled":true}"#
    );
    assert_eq!(
        request(
            &mut state,
            &mut desktop,
            &switch(revision, "first-switch"),
            114
        )
        .body,
        switched.body
    );
    assert_eq!(desktop.writes, 1);
    desktop.mismatch = true;
    let toggle = post("/v2/resume/toggle", &auth, r#"{"enabled":false}"#);
    assert_eq!(request(&mut state, &mut desktop, &toggle, 115).code, 409);
}

#[test]
fn desktop_toggles_require_live_write_session_csrf_and_exact_boolean() {
    for path in ["/v2/auto-relay/toggle", "/v2/notifications/toggle"] {
        for write in [false, true] {
            let mut state = appliance();
            let mut desktop = FixtureDesktop::default();
            let (cookie, csrf) = pair_with_permission(&mut state, &mut desktop, write);
            let auth = format!("{cookie}X-NX-CSRF: {csrf}\r\n");
            let mut call = |raw: String| request(&mut state, &mut desktop, &raw, 106);
            let on = r#"{"enabled":true}"#;
            for headers in ["", &cookie, &format!("{cookie}X-NX-CSRF: wrong\r\n")] {
                assert_eq!(call(post(path, headers, on)).code, 403);
            }
            assert_eq!(call(get(path, &cookie)).code, 405);
            assert_eq!(
                call(post(path, &auth, on).replace(ORIGIN, "https://invalid.test")).code,
                403
            );
            if !write {
                assert_eq!(call(post(path, &auth, on)).code, 403);
                continue;
            }
            for bad in [
                "{}",
                r#"{"enabled":1}"#,
                r#"{"enabled":true,"elevated":true}"#,
            ] {
                assert_eq!(call(post(path, &auth, bad)).code, 400);
            }
            let auto = path == "/v2/auto-relay/toggle";
            for enabled in [true, false] {
                let result = call(post(path, &auth, &format!(r#"{{"enabled":{enabled}}}"#)));
                assert_eq!(result.code, 200);
                assert_eq!(data(&result).bool_at("enabled"), Some(enabled));
                let status = data(&call(get("/v2/status", &cookie)));
                let options = status.get("desktopControls").unwrap();
                assert_eq!(options.bool_at("autoRelay"), Some(enabled && auto));
                assert_eq!(options.bool_at("notifications"), Some(enabled && !auto));
                assert_eq!(
                    status.get("resume").unwrap().bool_at("autoRelay"),
                    Some(enabled && auto)
                );
                assert_eq!(
                    status.get("resume").unwrap().bool_at("enabled"),
                    Some(false)
                );
            }
            desktop.mismatch = true;
            assert_eq!(
                request(&mut state, &mut desktop, &post(path, &auth, on), 107).code,
                409
            );
        }
    }
}

#[test]
fn http_rejection_matrix_and_assets() {
    let mut state = appliance();
    let mut desktop = FixtureDesktop::default();
    let (cookie, _) = pair(&mut state, &mut desktop);
    let invalid = [
        (get("/v2/status", "").replace(HOST, "bad.invalid"), 403),
        (get("/v2/status", "Origin: https://bad.invalid\r\n"), 403),
        (get("/v2/status", "Cookie: a=b\r\nCookie: c=d\r\n"), 400),
        (get("/v2/status", ""), 403),
        (get("/v2/status", "Transfer-Encoding: chunked\r\n"), 400),
        (get("/v2/status", "X-Forwarded-For: 127.0.0.1\r\n"), 403),
        (get("/v2/status?", &cookie), 400),
        (get("/v2/control", &cookie), 403),
        (get("/missing", ""), 404),
        (
            post("/v2/resume/toggle", &cookie, r#"{"enabled":true}"#),
            403,
        ),
        (
            post(
                "/v2/resume/toggle",
                &format!("{cookie}X-NX-CSRF: wrong\r\n"),
                r#"{"enabled":true}"#,
            ),
            403,
        ),
        (post("/v2/pair", "", &"x".repeat(8193)), 413),
        (post("/v2/pair", "", "[]"), 400),
        (
            post("/v2/pair", "", "{}").replace("application/json", "text/plain"),
            415,
        ),
        (get("/v2/pair", ""), 405),
    ];
    for (raw, code) in invalid {
        assert_eq!(
            request(&mut state, &mut desktop, &raw, 106).code,
            code,
            "{raw:.200}"
        );
    }
    let ticket = state.issue(Mode::Wifi, ORIGIN, None, 106).unwrap();
    let raw = post("/v2/pair", "", &format!(r#"{{"ticket":"{ticket}"}}"#));
    assert_eq!(request(&mut state, &mut desktop, &raw, 226).code, 403);
    let html = request(&mut state, &mut desktop, &get("/", ""), 226);
    assert_eq!(html.code, 200);
    let html = std::str::from_utf8(&html.body).unwrap();
    for forbidden in ["pywebview", "__NXV__", "__SRI_"] {
        assert!(!html.contains(forbidden));
    }
    assert_eq!(
        request(&mut state, &mut desktop, &get("/app.js", ""), 226).code,
        409
    );
    let version = nx_desktop::mobile_http::asset_version();
    for name in ["app.js", "vendor.js"] {
        let direct = get(&format!("/{name}?v={version}"), "");
        let published = get(&format!("/assets/{version}/{name}?v={version}"), "");
        let asset = request(&mut state, &mut desktop, &direct, 226);
        let module = request(&mut state, &mut desktop, &published, 226);
        assert_eq!(asset.code, 200, "{name}");
        assert_eq!(module.code, 200, "{name}");
        assert!(!asset.body.is_empty(), "{name}");
        assert_eq!(module.body, asset.body, "{name}");
    }
    let base = format!("/assets/{version}/");
    assert!(html.contains("rel=\"manifest\" href=\"./manifest.webmanifest\""));
    assert!(html.contains("rel=\"apple-touch-icon\" sizes=\"180x180\""));
    let manifest = request(
        &mut state,
        &mut desktop,
        &get("/manifest.webmanifest", ""),
        226,
    );
    assert_eq!(manifest.code, 200);
    let mut wire = Vec::new();
    manifest.write(&mut wire, Mode::Private).unwrap();
    assert!(wire.starts_with(b"HTTP/1.1 200 OK\r\nContent-Type: application/manifest+json"));
    let manifest = Json::parse_bytes(&manifest.body).unwrap();
    assert_eq!(manifest.str_at("name"), Some("nx"));
    assert_eq!(manifest.str_at("short_name"), Some("nx"));
    assert_eq!(manifest.str_at("display"), Some("standalone"));
    assert_eq!(manifest.str_at("start_url"), Some("/"));
    assert_eq!(manifest.str_at("scope"), Some("/"));
    for size in [32u32, 180, 192, 512] {
        let name = format!("nx-icon-{size}.png");
        let icon = request(
            &mut state,
            &mut desktop,
            &get(&format!("{base}{name}"), ""),
            226,
        );
        assert_eq!(icon.code, 200, "{name}");
        wire.clear();
        icon.write(&mut wire, Mode::Private).unwrap();
        assert!(wire.starts_with(b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n"));
        assert_eq!(&icon.body[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&icon.body[16..20], &size.to_be_bytes());
        assert_eq!(&icon.body[20..24], &size.to_be_bytes());
        if size >= 192 {
            assert!(manifest
                .get("icons")
                .and_then(Json::as_array)
                .unwrap()
                .iter()
                .any(|entry| entry.str_at("src") == Some(format!("{base}{name}").as_str())));
        }
    }
}

#[test]
fn loopback_channel_upgrade_requires_csrf_and_revokes_live_connections() {
    let mut state = appliance();
    let mut desktop = FixtureDesktop::default();
    let (cookie, csrf) = pair(&mut state, &mut desktop);
    let listener = Listener::bind(
        Mode::Private,
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        Ipv4Addr::LOCALHOST,
        32,
        "",
    )
    .unwrap();
    for (path, valid) in [
        ("/v2/control", true),
        ("/v2/frames", false),
        ("/v2/frames", true),
    ] {
        let mut client = TcpStream::connect(listener.addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        let headers = format!("{cookie}Origin: {ORIGIN}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Extensions: permessage-deflate\r\n");
        let raw = get(path, &headers);
        let response = request(&mut state, &mut desktop, &raw, 110);
        assert_eq!(response.code, 101);
        assert_eq!(request(&mut state, &mut desktop, &raw, 110).code, 403);
        let worker = std::thread::spawn(move || response.serve(server, Mode::Wifi));
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            client.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = std::str::from_utf8(&head).unwrap();
        assert!(head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        assert!(!head.contains("Extensions"));
        let csrf = if valid { csrf.as_str() } else { "wrong" };
        send(
            &mut client,
            1,
            format!(r#"{{"csrf":"{csrf}"}}"#).as_bytes(),
            true,
        )
        .unwrap();
        let mut frames = Frames::new(false, 8192);
        if valid {
            if path == "/v2/control" {
                let frame = frames
                    .recv(&mut client, Instant::now() + Duration::from_secs(2))
                    .unwrap();
                assert_eq!(
                    Json::parse_bytes(&frame.body).unwrap().str_at("type"),
                    Some("list")
                );
            }
            send(&mut client, 1, br#"{"type":"ping"}"#, true).unwrap();
            assert_eq!(
                frames
                    .recv(&mut client, Instant::now() + Duration::from_secs(2))
                    .unwrap()
                    .body,
                br#"{"type":"pong"}"#
            );
            state.revoke_control();
        }
        assert_eq!(
            frames
                .recv(&mut client, Instant::now() + Duration::from_secs(2))
                .unwrap()
                .opcode,
            8
        );
        worker.join().unwrap().unwrap();
    }
}
#[cfg(windows)]
mod relay {
    use super::*;
    use nx_desktop::relay_client::{encode, Client, FileCounters, LoopbackWire, Slot, Wire};
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};

    struct Relay(Child);

    impl Drop for Relay {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Relay {
        fn start(allow: &std::path::Path, public: &std::path::Path) -> (Self, SocketAddr) {
            let server = std::env::var_os("NX_RESCAN_RELAY")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../../tools/nx-relay/server.mjs")
                });
            let mut relay = Self(
                Command::new("node")
                    .arg(server)
                    .env("NX_ORIGIN", ORIGIN)
                    .env("NX_BIND", "127.0.0.1")
                    .env("NX_PORT", "0")
                    .env("NX_HOSTS", allow)
                    .env("NX_PUBLIC", public)
                    .env_remove("NX_ROUTES")
                    .stdout(Stdio::piped())
                    .spawn()
                    .expect("Node 22+ is required for local relay tests"),
            );
            let mut ready = String::new();
            BufReader::new(relay.0.stdout.take().unwrap())
                .read_line(&mut ready)
                .unwrap();
            let port: u16 = ready
                .trim()
                .strip_prefix("Node relay listening on 127.0.0.1 port ")
                .expect("run npm ci --ignore-scripts in tools/nx-relay")
                .parse()
                .unwrap();
            (relay, (Ipv4Addr::LOCALHOST, port).into())
        }
    }
    use std::{fs, net::SocketAddr, path::PathBuf};

    const ORIGIN: &str = "https://relay.example.invalid";
    const HOST: &str = "relay.example.invalid";

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Phone<'a> {
        addr: SocketAddr,
        host: &'a str,
        slot: &'a Slot,
        cookie: String,
    }
    impl Phone<'_> {
        fn exchange(&mut self, path: &str, boxed: &str) -> (u16, Vec<u8>) {
            let addr = self.addr;
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(6)))
                .unwrap();
            let target = format!("/h/{}/{}{}", self.host, self.slot.name(), path);
            let post = matches!(
                path,
                LEDGER
                    | "/v2/pair"
                    | "/v2/accounts/switch"
                    | "/v2/resume/toggle"
                    | "/v2/auto-relay/toggle"
                    | "/v2/notifications/toggle"
                    | "/v2/notifications/query"
                    | "/v2/notifications/resolve"
                    | "/v2/providers/refresh"
                    | "/v2/files/upload"
            );
            let mut extra = String::new();
            if !self.cookie.is_empty() {
                extra = format!("Cookie: {}\r\n", self.cookie);
            }
            if post {
                let body = nx_vault::base64::decode_url(boxed).unwrap();
                write!(stream, "POST {target} HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {ORIGIN}\r\nSec-Fetch-Site: same-origin\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body).unwrap();
            } else {
                write!(stream, "GET {target} HTTP/1.1\r\nHost: {HOST}\r\nOrigin: {ORIGIN}\r\nSec-Fetch-Site: same-origin\r\nX-NX-Box: {boxed}\r\n{extra}Connection: close\r\n\r\n").unwrap();
            }
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).unwrap();
            let split = bytes
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .unwrap();
            let header = std::str::from_utf8(&bytes[..split]).unwrap();
            let code = header.split_whitespace().nth(1).unwrap().parse().unwrap();
            if let Some(cookie) = header.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("set-cookie")
                    .then(|| value.trim().split(';').next().unwrap())
            }) {
                self.cookie = cookie.into();
            }
            let mut body = &bytes[split + 4..];
            if header
                .lines()
                .any(|line| line.eq_ignore_ascii_case("transfer-encoding: chunked"))
            {
                let mut decoded = Vec::new();
                loop {
                    let end = body
                        .windows(2)
                        .position(|window| window == b"\r\n")
                        .unwrap();
                    let size =
                        usize::from_str_radix(std::str::from_utf8(&body[..end]).unwrap(), 16)
                            .unwrap();
                    if size == 0 {
                        break;
                    }
                    body = &body[end + 2..];
                    decoded.extend_from_slice(&body[..size]);
                    body = &body[size + 2..];
                }
                return (code, decoded);
            }
            (code, body.to_vec())
        }
    }

    fn payload(data: Json, csrf: Option<&str>, challenge: Option<&str>) -> Json {
        Json::Array(vec![
            data,
            csrf.map_or(Json::Null, Json::from),
            challenge.map_or(Json::Null, Json::from),
        ])
    }

    struct Host {
        client: Client<FileCounters>,
        wire: LoopbackWire,
        state: Mobile,
        desktop: FixtureDesktop,
    }
    impl Host {
        fn exchange(&mut self, phone: &mut Phone<'_>, path: &str, boxed: &str) -> (u16, Vec<u8>) {
            std::thread::scope(|scope| {
                let request = scope.spawn(|| phone.exchange(path, boxed));
                assert!(self
                    .client
                    .service_one(&mut self.wire, &mut self.state, &mut self.desktop, 101)
                    .unwrap());
                request.join().unwrap()
            })
        }

        fn call(
            &mut self,
            phone: &mut Phone<'_>,
            path: &str,
            seq: u64,
            request: Json,
        ) -> (u16, Json) {
            let nonce = [seq as u8; 16];
            let boxed = phone.slot.seal_request(path, seq, nonce, &request).unwrap();
            let (code, body) = self.exchange(phone, path, &boxed);
            if path == "/v2/status" && self.desktop.pool > 0 {
                let pool = self.desktop.pool;
                eprintln!(
                    "status: {pool} accounts, HTTP {code}, {} encrypted bytes",
                    body.len()
                );
                assert!(body.len() < 32_720);
            }
            let decoded = phone
                .slot
                .open_response(path, seq, nonce, code, &encode(&body))
                .unwrap_or_else(|_| {
                    panic!(
                        "relay response {path} seq={seq} status={code} bytes={}",
                        body.len()
                    )
                });
            (code, decoded)
        }

        fn upload(&mut self, phone: &mut Phone<'_>, mut seq: u64, content: &[u8]) {
            let id = "ba7816bf8f01cfea414140de5dae2223";
            for body in [
                Json::object([
                    ("action", "start".into()),
                    ("id", id.into()),
                    ("name", "relay.bin".into()),
                    ("size", (content.len() as i64).into()),
                ]),
                Json::object([
                    ("action", "chunk".into()),
                    ("id", id.into()),
                    ("bytes", encode(content).into()),
                    ("offset", 0.into()),
                ]),
                Json::object([("action", "finish".into()), ("id", id.into())]),
            ] {
                let (code, session) = self.call(
                    phone,
                    "/v2/session",
                    seq,
                    payload(Json::parse("{}").unwrap(), None, None),
                );
                assert_eq!(code, 200);
                let (code, result) = self.call(
                    phone,
                    "/v2/files/upload",
                    seq + 1,
                    payload(body, session.str_at("csrf"), session.str_at("challenge")),
                );
                assert_eq!(code, 200);
                assert_eq!(result.bool_at("ok"), Some(true), "{result:?}");
                seq += 2;
            }
        }
    }

    fn notification_reads_and_challenged_writes(carrier: &mut Host, phone: &mut Phone<'_>) {
        let empty = || Json::object([] as [(&str, Json); 0]);
        let (code, session) = carrier.call(phone, "/v2/session", 8, payload(empty(), None, None));
        assert_eq!(code, 200);
        let csrf = session.str_at("csrf");
        let query = "/v2/notifications/query";
        assert_eq!(
            carrier
                .call(phone, query, 9, payload(empty(), None, None))
                .0,
            403
        );
        for (seq, path, body) in [
            (10, query, empty()),
            (11, query, empty()),
            (
                12,
                "/v2/notifications/resolve",
                Json::object([("targetRef", "123".into())]),
            ),
        ] {
            let (code, result) = carrier.call(phone, path, seq, payload(body, csrf, None));
            assert_eq!(code, 409, "{path}");
            assert_eq!(result.str_at("reason"), Some("notifications_disabled"));
        }
        // Polling must leave the outstanding write challenge intact.
        let on = || Json::object([("enabled", true.into())]);
        let request = payload(on(), csrf, session.str_at("challenge"));
        assert_eq!(carrier.call(phone, "/v2/resume/toggle", 13, request).0, 200);
        for (i, path) in [
            "/v2/accounts/switch",
            "/v2/resume/toggle",
            "/v2/auto-relay/toggle",
            "/v2/notifications/toggle",
            "/v2/providers/refresh",
            "/v2/files/upload",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                carrier
                    .call(phone, path, 14 + i as u64, payload(on(), csrf, None))
                    .0,
                403,
                "{path}"
            );
        }
    }

    #[test]
    fn direct_device_grant_survives_restart_but_not_revoke() {
        let dir = Temp(
            PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("nx-direct-{}", nx_vault::random_hex(10))),
        );
        fs::create_dir_all(&dir.0).unwrap();
        let mut first = appliance();
        first.load_devices(&dir.0, 100).unwrap();
        let mut desktop = FixtureDesktop::default();
        let (cookie, old_csrf) = pair(&mut first, &mut desktop);
        let rows = first.devices(106);
        let id = rows.as_array().unwrap()[0].str_at("id").unwrap();
        assert!(first.rename(id, "test phone"));
        let path = dir.0.join("mobile-paired.dat");
        let bytes = fs::read_to_string(&path).unwrap();
        assert!(bytes.contains("dpapi-current-user"));
        assert!(!bytes.contains("test phone") && !bytes.contains(id) && !bytes.contains(&old_csrf));
        first.issue(Mode::Wifi, super::ORIGIN, None, 106).unwrap();
        drop(first);
        let mut after = appliance();
        after.load_devices(&dir.0, 107).unwrap();
        assert!(!after.pairing());
        assert_eq!(
            after.devices(107).as_array().unwrap()[0].str_at("name"),
            Some("test phone")
        );
        let resp = request(&mut after, &mut desktop, &get("/v2/session", &cookie), 108);
        assert_eq!(resp.code, 200);
        assert_ne!(data(&resp).str_at("csrf"), Some(old_csrf.as_str()));
        // Block replacement while allowing reads, exactly as a Windows
        // reader without FILE_SHARE_DELETE would during an update.
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        assert!(!after.revoke(id));
        assert_eq!(
            request(&mut after, &mut desktop, &get("/v2/session", &cookie), 108).code,
            403
        );
        assert_eq!(
            after.devices(108).as_array().unwrap()[0].bool_at("retry"),
            Some(true)
        );
        drop(held);
        assert!(after.revoke(id));
        let mut clean = appliance();
        clean.load_devices(&dir.0, 109).unwrap();
        assert_eq!(
            request(&mut clean, &mut desktop, &get("/v2/session", &cookie), 109).code,
            403
        );
    }

    // Driven only by the isolated browser fixture. No real desktop, store,
    // account, public relay or input controller is connected to this host.
    #[test]
    #[ignore = "requires the loopback Chrome restart fixture"]
    fn browser_restart_host() {
        let env = |name| std::env::var(name).unwrap();
        let root = PathBuf::from(env("NX_FIXTURE_ROOT"));
        assert!(root.join("fixture-only").is_file());
        let addr: SocketAddr = env("NX_FIXTURE_ADDR").parse().unwrap();
        assert!(addr.ip().is_loopback());
        let origin = format!(
            "https://127.0.0.1:{}",
            env("NX_FIXTURE_TLS").parse::<u16>().unwrap()
        );
        let host = encode(&[11; 16]);
        let rescan = std::env::var("NX_FIXTURE_RESCAN").ok();
        let mut state = appliance();
        state.load_devices(&root, 101).unwrap();
        let mut desktop = FixtureDesktop {
            inbox: Some(root.join("手机收件箱")),
            ..FixtureDesktop::default()
        };
        let mut fresh = env("NX_FIXTURE_FRESH") == "1";
        let mut connected = false;
        let mut rescanned = false;
        for _ in 0..180 {
            let Ok(mut wire) = LoopbackWire::connect(addr, &origin) else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let mut client = Client::new(
                origin.clone(),
                host.clone(),
                FileCounters(root.join("relay-sequence.json")),
            );
            if client.authenticate(&mut wire, &encode(&[22; 32])).is_err() {
                continue;
            }
            client.unlocked(true);
            if fresh {
                let name = encode(&[31; 16]);
                let slot = Slot::new(&origin, &host, &name, [42; 32], [53; 32]).unwrap();
                wire.send(&client.bind(slot, 120).unwrap()).unwrap();
                let ticket = state.issue(Mode::Relay, &origin, Some(name), 100).unwrap();
                // Private pipe to the parent process, never a log file.
                println!("fixture-ticket {ticket}");
                fresh = false;
            } else {
                let binds = client.restored_bindings(&state, 101).unwrap();
                assert_eq!(binds.len(), 1);
                for (_, _, record) in binds {
                    wire.send(&record).unwrap();
                }
            }
            println!("fixture-ready");
            connected = true;
            while matches!(
                client.service_one(&mut wire, &mut state, &mut desktop, 101),
                Ok(true)
            ) {
                if let Some(row) = state.pending(101).as_array().unwrap().first() {
                    assert!(state.decide(row.str_at("id").unwrap(), true, true, 101));
                }
                if let Some(reason) = rescan
                    .as_deref()
                    .filter(|_| !rescanned && root.join("rescan").is_file())
                {
                    rescanned = true;
                    if reason != "active" {
                        revoke_fixture_device(&mut state);
                        let old = encode(&[31; 16]);
                        let record = if reason == "expired" {
                            Json::Array(vec!["bind".into(), old.into(), Json::Int(1)])
                        } else {
                            Json::Array(vec!["unbind".into(), old.into()])
                        };
                        wire.send(&record).unwrap();
                    }
                    let name = encode(&[32; 16]);
                    let next = Slot::new(&origin, &host, &name, [43; 32], [54; 32]).unwrap();
                    wire.send(&client.bind(next, 120).unwrap()).unwrap();
                    let ticket = state.issue(Mode::Relay, &origin, Some(name), 101).unwrap();
                    println!("fixture-rescan {ticket}");
                }
            }
        }
        assert!(connected);
    }

    fn revoke_fixture_device(state: &mut Mobile) {
        let rows = state.devices(101);
        let [row] = rows.as_array().unwrap() else {
            panic!("expected one paired fixture device");
        };
        assert!(state.revoke(row.str_at("id").unwrap()));
    }

    #[test]
    #[ignore = "requires the loopback Chrome rescan fixture"]
    fn browser_direct_host() {
        let root = PathBuf::from(std::env::var("NX_FIXTURE_ROOT").unwrap());
        assert!(root.join("fixture-only").is_file());
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut state = appliance();
        let mut desktop = FixtureDesktop {
            inbox: Some(root.join("手机收件箱")),
            ..FixtureDesktop::default()
        };
        let ticket = state.issue(Mode::Wifi, &origin, None, 101).unwrap();
        println!("fixture-origin {origin}");
        println!("fixture-ticket {ticket}");
        let end = Instant::now() + Duration::from_secs(60);
        let mut rescanned = false;
        while Instant::now() < end {
            let now = 161 - end.saturating_duration_since(Instant::now()).as_secs();
            state.observe("fixture", now);
            if !rescanned && root.join("rescan").is_file() {
                rescanned = true;
                revoke_fixture_device(&mut state);
                let next = state.issue(Mode::Wifi, &origin, None, now).unwrap();
                println!("fixture-rescan {next}");
            }
            match listener.accept() {
                Ok((mut stream, peer)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_millis(500)))
                        .unwrap();
                    let Ok(req) = Request::read(&mut stream) else {
                        continue;
                    };
                    let response = handle(
                        &mut state,
                        &mut desktop,
                        &req,
                        Direct {
                            mode: Mode::Wifi,
                            origin: &origin,
                            peer: &peer.ip().to_string(),
                        },
                        now,
                    );
                    if let Some(row) = state.pending(now).as_array().unwrap().first() {
                        assert!(state.decide(row.str_at("id").unwrap(), true, true, now));
                    }
                    std::thread::spawn(move || {
                        let _ = response.serve(stream, Mode::Wifi);
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("{error}"),
            }
        }
    }

    #[test]
    fn encrypted_roundtrip_against_node_relay() {
        encrypted_roundtrip(0, 200);
    }

    #[test]
    fn encrypted_status_fits_dual_window_accounts() {
        for count in [65, 80, 100, 108, 109, 128] {
            encrypted_roundtrip(count, 200);
        }
    }

    #[test]
    fn r2_encrypted_status_fits_retained_dual_windows() {
        for pool in [128, 140] {
            for aged in [false, true] {
                status_roundtrip(pool, 200, false, Some(aged), None);
            }
        }
    }

    #[test]
    fn r3_web_status_four_byte_aliases_with_wallets() {
        status_roundtrip(
            140,
            200,
            false,
            Some(true),
            Some(|i| format!("{}{i:03}", "𠀀".repeat(21))),
        );
    }

    #[test]
    fn r3_web_status_full_width_suffixes_with_wallets() {
        status_roundtrip(
            140,
            200,
            false,
            Some(true),
            Some(|i| {
                let suffix: String = format!("{i:03}")
                    .bytes()
                    .map(|d| char::from_u32('０' as u32 + (d - b'0') as u32).unwrap())
                    .collect();
                format!("{}{suffix}", "长".repeat(21))
            }),
        );
    }

    #[test]
    fn encrypted_status_reports_capacity_instead_of_truncating() {
        encrypted_roundtrip(256, 413);
    }

    fn wallet_fixtures() -> (Json, Json) {
        let mut provider = Json::parse(
            r#"{
            "id":"0123456789abcdef0123456789abcdef","provider":"deepseek",
            "account":"private@example.invalid","region":"cn",
            "refreshing":false,"status":"pending","snapshot":null
        }"#,
        )
        .unwrap();
        let pending = provider.clone();
        provider.set("status", "ok".into());
        provider.set(
            "snapshot",
            Json::parse(
                r#"{
            "captured_at":1798042200,"stale":false,"delayed":false,
            "available_for_api":true,"billing":null,"wallets":[{
                "available":{"currency":"CNY","amount":"12.34"},
                "purchased":{"currency":"CNY","amount":"10"},
                "granted":{"currency":"CNY","amount":"2.34"}
            }]
        }"#,
            )
            .unwrap(),
        );
        (pending, provider)
    }

    fn staggered_status(
        carrier: &mut Host,
        phone: &mut Phone<'_>,
        session: &Json,
        baseline: &Json,
    ) {
        let (pending, provider) = wallet_fixtures();
        let mut seq = 6;
        let original = baseline.get("accounts").unwrap().as_array().unwrap();
        for providers in [vec![], vec![pending], vec![provider]] {
            carrier.desktop.staggered_providers = Some(Json::Array(providers.clone()));
            for csrf in [None, Some(session.str_at("csrf").unwrap())] {
                let (code, status) = carrier.call(
                    phone,
                    "/v2/status",
                    seq,
                    payload(Json::parse("{}").unwrap(), csrf, None),
                );
                seq += 1;
                assert_eq!(code, 200);
                let rows = status.get("accounts").unwrap().as_array().unwrap();
                assert_eq!(rows.len(), original.len());
                assert_eq!(status.int_at("capturedAt"), Some(1_798_042_200));
                assert_eq!(
                    status.get("current").unwrap().int_at("updatedAt"),
                    Some(1_798_041_946)
                );
                for key in ["currentId", "nextId", "autoNextId"] {
                    assert_eq!(status.str_at(key), baseline.str_at(key));
                }
                for (i, (row, expected)) in rows.iter().zip(original).enumerate() {
                    assert_eq!(
                        row.int_at("updatedAt").or(status.int_at("capturedAt")),
                        Some(1_798_041_946 + 2 * i as i64)
                    );
                    for key in ["id", "accountRef"] {
                        assert_eq!(row.str_at(key), expected.str_at(key));
                    }
                    let windows = row.get("windows").unwrap().as_array().unwrap();
                    assert_eq!(windows.len(), 2);
                    let name = row.str_at("name").unwrap();
                    assert!(
                        name.starts_with("pe")
                            && name.trim_end_matches("...").ends_with(&i.to_string()),
                        "{name}"
                    );
                    if csrf.is_some() {
                        assert_eq!(name, format!("person{i}..."));
                    }
                    for (w, minutes) in windows.iter().zip([300, 10080]) {
                        assert_eq!(w.number_at("remaining"), Some(87.7));
                        assert_eq!(w.int_at("resetsAt"), Some(1_798_042_200 + minutes * 60));
                        if csrf.is_some() {
                            assert_eq!(
                                w.str_at("label"),
                                Some(if minutes == 300 { "5h" } else { "周" })
                            );
                        } else {
                            assert_eq!(w.int_at("durationMins"), Some(minutes));
                        }
                    }
                }
                let projected = status.get("provider_accounts").unwrap().as_array().unwrap();
                assert_eq!(projected.len(), providers.len());
                for (actual, expected) in projected.iter().zip(&providers) {
                    assert_eq!(actual.str_at("status"), expected.str_at("status"));
                    assert_eq!(actual.get("snapshot"), expected.get("snapshot"));
                }
                assert!(!status.to_compact().unwrap().contains('@'));
            }
        }
    }

    #[test]
    fn b1_locked_relay_toggle_retries_without_revocation() {
        run_encrypted_roundtrip(0, 200, true);
    }

    fn encrypted_roundtrip(pool: usize, expected_status: u16) {
        run_encrypted_roundtrip(pool, expected_status, false);
    }

    fn run_encrypted_roundtrip(pool: usize, expected_status: u16, locked: bool) {
        status_roundtrip(pool, expected_status, locked, None, None);
    }
    fn status_roundtrip(
        pool: usize,
        expected_status: u16,
        locked: bool,
        retained: Option<bool>,
        alias: Option<fn(usize) -> String>,
    ) {
        let dir = Temp(
            PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
                .join(format!("nx-mobile-relay-{}", nx_vault::random_hex(10))),
        );
        let public = dir.0.join("public");
        fs::create_dir_all(&public).unwrap();
        for asset in nx_desktop::assets::mobile_assets() {
            fs::write(public.join(asset.name), asset.bytes).unwrap();
        }
        let host = encode(&[11; 16]);
        let secret = [22; 32];
        let allow = dir.0.join("hosts.json");
        fs::write(
            &allow,
            format!(
                r#"{{"{host}":"{}"}}"#,
                encode(&nx_vault::sha256::sha256(&secret))
            ),
        )
        .unwrap();
        let (relay, addr) = Relay::start(&allow, &public);
        let counters = dir.0.join("counter.json");
        let mut client = Client::new(ORIGIN.into(), host.clone(), FileCounters(counters.clone()));
        let mut wire = LoopbackWire::connect(addr, ORIGIN).unwrap();
        client.authenticate(&mut wire, &encode(&secret)).unwrap();
        let names = [encode(&[31; 16]), encode(&[32; 16])];
        let slot = |name| Slot::new(ORIGIN, &host, name, [42; 32], [53; 32]).unwrap();
        let slots = [slot(&names[0]), slot(&names[1])];
        let golden = slots[0]
            .seal_request(
                "/v2/status",
                7,
                [7; 16],
                &payload(Json::parse("{}").unwrap(), None, None),
            )
            .unwrap();
        // Independent Node.js HKDF/AES-GCM result for these fixture inputs.
        assert_eq!(
            golden,
            "AAAAAAAAAAcHBwcHBwcHBwcHBwcHBwcH5rs3YgVA5PV2Yl4NHPQRwFrMI7PYKx_u1juvAIFO"
        );
        for name in &names {
            wire.send(&client.bind(slot(name), 120).unwrap()).unwrap();
            assert_eq!(
                wire.recv().unwrap().unwrap().as_array().unwrap()[0].as_str(),
                Some("bound")
            );
        }
        let mut state = appliance();
        state.load_devices(&dir.0, 100).unwrap();
        state.observe("fixture-account", 100);
        let ticket = state
            .issue(Mode::Relay, ORIGIN, Some(names[0].clone()), 100)
            .unwrap();
        client.unlocked(true);
        let inbox = dir.0.join("inbox");
        let mut carrier = Host {
            client,
            wire,
            state,
            desktop: FixtureDesktop {
                pool,
                retained: retained.is_some(),
                aged: retained.unwrap_or(false),
                alias,
                staggered_providers: alias.map(|_| {
                    let (_, provider) = wallet_fixtures();
                    let mut other = provider.clone();
                    other.set("id", "1123456789abcdef0123456789abcdef".into());
                    Json::Array(vec![provider, other])
                }),
                inbox: Some(inbox.clone()),
                ..FixtureDesktop::default()
            },
        };
        let mut phone = Phone {
            addr,
            host: &host,
            slot: &slots[0],
            cookie: String::new(),
        };
        let (code, proof) = carrier.call(
            &mut phone,
            "/v2/pair",
            1,
            payload(Json::object([("ticket", Json::from(ticket))]), None, None),
        );
        assert_eq!(code, 202);
        assert!(carrier.state.decide(
            proof.str_at("id").unwrap(),
            true,
            pool == 0 || retained.is_some(),
            101
        ));
        assert_eq!(
            carrier
                .call(&mut phone, "/v2/pair", 2, payload(proof, None, None))
                .0,
            200
        );
        let (code, session) = carrier.call(
            &mut phone,
            "/v2/session",
            3,
            payload(Json::parse("{}").unwrap(), None, None),
        );
        assert_eq!(code, 200);
        assert_eq!(session.str_at("route"), Some("relay"));
        if let Some(aged) = retained {
            for (seq, csrf) in [(4, None), (5, session.str_at("csrf"))] {
                let (code, status) = carrier.call(
                    &mut phone,
                    "/v2/status",
                    seq,
                    payload(Json::parse("{}").unwrap(), csrf, None),
                );
                let size = status.to_bytes().unwrap().len();
                eprintln!(
                    "pool={pool} aged={aged} web={} code={code} size={size}",
                    csrf.is_some()
                );
                assert_eq!(code, 200);
                assert!(size + 28 < 32720);
                let rows = status.get("accounts").unwrap().as_array().unwrap();
                assert_eq!(rows.len(), pool);
                assert_eq!(rows[0].str_at("id"), status.str_at("currentId"));
                assert_eq!(rows[1].str_at("id"), status.str_at("nextId"));
                if alias.is_some() {
                    let providers = status.get("provider_accounts").unwrap().as_array().unwrap();
                    assert_eq!(providers.len(), 2);
                    assert!(providers
                        .iter()
                        .all(|r| r.get_path(&["snapshot", "wallets"]).is_some()));
                }
                for (i, row) in rows.iter().enumerate() {
                    assert_eq!(row.bool_at("stale"), Some(true));
                    if csrf.is_none() {
                        assert_eq!(row.bool_at("available"), Some(false));
                        assert!(row.str_at("accountRef").is_some());
                    } else {
                        let name = row.str_at("name").unwrap();
                        if let Some(alias) = alias {
                            let original = alias(i);
                            let suffix = &original[original.char_indices().nth(21).unwrap().0..];
                            assert!(
                                name.starts_with(original.chars().next().unwrap())
                                    && name.ends_with(suffix)
                            );
                        } else if aged {
                            assert_eq!(name, format!("{}{:03}", "长".repeat(21), i));
                        } else {
                            assert_eq!(name, format!("Sensitive customer {i}"));
                        }
                        assert_eq!(row.get("windows").unwrap().as_array().unwrap().len(), 2);
                    }
                    let age = if aged {
                        900 + 2 * (pool - 1 - i) as i64
                    } else {
                        0
                    };
                    assert_eq!(
                        row.int_at("updatedAt").or(status.int_at("capturedAt")),
                        Some(1_798_042_200 - age)
                    );
                }
            }
            return;
        }
        let (code, status) = carrier.call(
            &mut phone,
            "/v2/status",
            4,
            payload(Json::parse("{}").unwrap(), None, None),
        );
        assert_eq!(code, expected_status, "pool={pool}");
        if code == 413 {
            assert_eq!(status.str_at("error"), Some("status_too_large"));
            assert!(!status.contains_key("accounts"));
            return;
        }
        assert_eq!(status.bool_at("ok"), Some(true));
        if pool > 0 {
            assert_eq!(session.bool_at("write"), Some(false));
            let raw = status.to_compact().unwrap();
            assert!(
                !raw.contains('@')
                    && !raw.contains("Sensitive customer")
                    && !raw.contains("fixture-secret")
            );
            let rows = status.get("accounts").unwrap().as_array().unwrap();
            assert_eq!(rows.len(), pool);
            assert_eq!(rows[0].bool_at("current"), Some(true));
            assert_eq!(rows[0].str_at("id"), status.str_at("currentId"));
            assert_eq!(rows[1].str_at("id"), status.str_at("nextId"));
            assert_eq!(rows[1].str_at("id"), status.str_at("autoNextId"));
            let recommendation = status.get("recommendation").unwrap();
            assert_eq!(recommendation.bool_at("eligible"), Some(true));
            assert_eq!(recommendation.int_at("expiresAt"), Some(1_798_042_800));
            assert_eq!(recommendation.str_at("reasonCode"), Some("headroom"));
            let current = status.get("current").unwrap();
            assert_eq!(current.str_at("id"), rows[0].str_at("id"));
            assert_eq!(current.str_at("name"), rows[0].str_at("name"));
            assert_eq!(current.get("windows"), rows[0].get("windows"));
            for field in ["id", "accountRef"] {
                let values: std::collections::HashSet<_> =
                    rows.iter().filter_map(|row| row.str_at(field)).collect();
                assert_eq!(values.len(), pool);
                assert!(!values.contains(""));
            }
            // Only redundant window labels are omitted under the relay cap.
            for (i, row) in rows.iter().enumerate() {
                let compact = pool == 128 && i != 0;
                let name = format!("person{i}...");
                assert_eq!(row.str_at("name"), Some(name.as_str()));
                assert_eq!(
                    row.int_at("updatedAt").or(status.int_at("capturedAt")),
                    Some(1_798_042_200)
                );
                assert_ne!(row.bool_at("available"), Some(false));
                let windows = row.get("windows").unwrap().as_array().unwrap();
                assert_eq!(windows.len(), 2);
                for (w, duration) in windows.iter().zip([300, 10080]) {
                    assert_eq!(w.int_at("durationMins"), Some(duration));
                    assert_eq!(
                        w.str_at("label"),
                        (!compact).then_some(if duration == 300 { "5h" } else { "周" })
                    );
                    assert_eq!(w.number_at("remaining"), Some(87.7));
                    assert_eq!(w.int_at("resetsAt"), Some(1_798_042_200 + duration * 60));
                }
            }
            assert_eq!(
                carrier
                    .call(
                        &mut phone,
                        LEDGER,
                        5,
                        payload(
                            Json::parse(QUERY).unwrap(),
                            session.str_at("csrf"),
                            session.str_at("challenge")
                        )
                    )
                    .0,
                200
            );
            if pool == 128 {
                staggered_status(&mut carrier, &mut phone, &session, &status);
            }
            return;
        }
        let args = || {
            payload(
                Json::parse(r#"{"enabled":true}"#).unwrap(),
                session.str_at("csrf"),
                session.str_at("challenge"),
            )
        };
        if locked {
            carrier.client.unlocked(false);
            let (code, body) = carrier.call(&mut phone, "/v2/resume/toggle", 5, args());
            assert_eq!(code, 503);
            assert_eq!(body.str_at("reason"), Some("screen_locked"));
            carrier.client.unlocked(true);
            assert_eq!(
                carrier
                    .call(
                        &mut phone,
                        "/v2/session",
                        6,
                        payload(Json::parse("{}").unwrap(), None, None)
                    )
                    .0,
                200
            );
            return;
        }
        assert_eq!(
            carrier.call(&mut phone, "/v2/resume/toggle", 5, args()).0,
            200
        );
        assert_eq!(
            carrier.call(&mut phone, "/v2/resume/toggle", 6, args()).0,
            403
        );
        let replay = slots[0]
            .seal_request(
                "/v2/status",
                4,
                [4; 16],
                &payload(Json::parse("{}").unwrap(), None, None),
            )
            .unwrap();
        assert_ne!(carrier.exchange(&mut phone, "/v2/status", &replay).0, 200);
        let stale = slots[0]
            .seal_request(
                "/v2/status",
                5,
                [19; 16],
                &payload(Json::parse("{}").unwrap(), None, None),
            )
            .unwrap();
        assert_ne!(carrier.exchange(&mut phone, "/v2/status", &stale).0, 200);
        assert_eq!(
            Json::parse_bytes(&fs::read(&counters).unwrap())
                .unwrap()
                .int_at(&names[0]),
            Some(6)
        );
        // A read remains available after a write consumed the one-shot challenge.
        let (code, page) = carrier.call(
            &mut phone,
            LEDGER,
            7,
            payload(
                Json::parse(QUERY).unwrap(),
                session.str_at("csrf"),
                session.str_at("challenge"),
            ),
        );
        assert_eq!(code, 200);
        assert_eq!(page.str_at("sourceRef"), session.str_at("sourceRef"));
        assert!(!page.get("rates").unwrap().as_array().unwrap().is_empty());
        notification_reads_and_challenged_writes(&mut carrier, &mut phone);
        let mut other = Phone {
            addr,
            host: &host,
            slot: &slots[1],
            cookie: phone.cookie.clone(),
        };
        let changed = slots[0]
            .seal_request(
                "/v2/status",
                7,
                [7; 16],
                &payload(Json::parse("{}").unwrap(), None, None),
            )
            .unwrap();
        assert_ne!(carrier.exchange(&mut other, "/v2/status", &changed).0, 200);
        assert_eq!(
            carrier
                .call(
                    &mut other,
                    "/v2/status",
                    7,
                    payload(Json::parse("{}").unwrap(), None, None)
                )
                .0,
            403
        );
        let epoch = carrier.state.epoch();
        drop(relay);
        assert!(!matches!(
            carrier.client.service_one(
                &mut carrier.wire,
                &mut carrier.state,
                &mut carrier.desktop,
                102
            ),
            Ok(true)
        ));
        assert_ne!(carrier.state.epoch(), epoch);
        let prior_csrf = session.str_at("csrf").unwrap();
        let mut stale = appliance();
        stale.load_devices(&dir.0, 102).unwrap();
        for restart in [false, true] {
            // First replace only the relay. Then discard the entire desktop
            // instance and recreate it with the same private data directory.
            if restart {
                carrier.state = Mobile::new([55; 32]);
                carrier.state.enabled = true;
                carrier.state.load_devices(&dir.0, 103).unwrap();
            }
            let (relay, addr) = Relay::start(&allow, &public);
            phone.addr = addr;
            carrier.wire = LoopbackWire::connect(phone.addr, ORIGIN).unwrap();
            carrier.client =
                Client::new(ORIGIN.into(), host.clone(), FileCounters(counters.clone()));
            carrier
                .client
                .authenticate(&mut carrier.wire, &encode(&secret))
                .unwrap();
            carrier.client.unlocked(true);
            let bindings = carrier
                .client
                .restored_bindings(&carrier.state, 103)
                .unwrap();
            assert_eq!(bindings.len(), 1);
            for (name, _, record) in bindings {
                assert_eq!(name, names[0]);
                carrier.wire.send(&record).unwrap();
                assert_eq!(
                    carrier.wire.recv().unwrap().unwrap().as_array().unwrap()[0].as_str(),
                    Some("bound")
                );
            }
            let seq = if restart { 40 } else { 30 };
            assert_ne!(carrier.exchange(&mut phone, "/v2/status", &replay).0, 200);
            assert_eq!(
                carrier.call(&mut phone, "/v2/resume/toggle", seq, args()).0,
                403
            );
            let (code, renewed) = carrier.call(
                &mut phone,
                "/v2/session",
                seq + 1,
                payload(Json::parse("{}").unwrap(), None, None),
            );
            assert_eq!(code, 200);
            if restart {
                assert_ne!(renewed.str_at("csrf"), Some(prior_csrf));
                assert_eq!(renewed.str_at("sourceRef"), session.str_at("sourceRef"));
            }
            assert_eq!(
                carrier
                    .call(
                        &mut phone,
                        "/v2/status",
                        seq + 2,
                        payload(Json::parse("{}").unwrap(), None, None)
                    )
                    .0,
                200
            );
            if !restart {
                let on = || {
                    payload(
                        Json::object([("enabled", true.into())]),
                        renewed.str_at("csrf"),
                        renewed.str_at("challenge"),
                    )
                };
                assert_eq!(
                    carrier
                        .call(&mut phone, "/v2/auto-relay/toggle", seq + 3, on())
                        .0,
                    200
                );
                assert!(carrier.desktop.auto_relay);
                assert_eq!(
                    carrier
                        .call(&mut phone, "/v2/notifications/toggle", seq + 4, on())
                        .0,
                    403
                );
                assert!(!carrier.desktop.notifications);
            }
            if restart {
                let content = [0xa5; 24 * 1024];
                carrier.upload(&mut phone, seq + 3, &content);
                let stored = fs::read(inbox.join("relay.bin")).unwrap();
                assert_eq!(
                    nx_vault::sha256::sha256(&stored),
                    nx_vault::sha256::sha256(&content)
                );
                assert_eq!(fs::read_dir(&inbox).unwrap().count(), 1);
            }
            drop(relay);
            carrier.client.disconnect(&mut carrier.state);
        }
        let devices = carrier.state.devices(104);
        let id = devices.as_array().unwrap()[0].str_at("id").unwrap();
        assert!(carrier
            .state
            .saved_slots("https://other.invalid", &host, 104)
            .is_empty());
        assert!(carrier
            .state
            .saved_slots(ORIGIN, &encode(&[1; 16]), 104)
            .is_empty());
        assert!(carrier
            .state
            .saved_slots(ORIGIN, &host, 104 + 30 * 86400)
            .is_empty());
        assert!(carrier.state.revoke(id));
        assert!(!stale.rename(id, "stale"));
        let mut after = appliance();
        after.load_devices(&dir.0, 105).unwrap();
        assert!(after.devices(105).as_array().unwrap().is_empty());
        assert!(after.saved_slots(ORIGIN, &host, 105).is_empty());
        fs::write(
            dir.0.join("mobile-paired.dat"),
            br#"{"schema":"nx-mobile-grants-v1","devices":[]}"#,
        )
        .unwrap();
        assert!(appliance().load_devices(&dir.0, 106).is_err());
    }
}
