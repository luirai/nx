use super::*;

fn invite_request(
    origin: &str,
    code: &str,
) -> Result<crate::relay_client::RelayIdentity, &'static str> {
    use crate::relay_client::{decode, RelayIdentity};
    use curl::easy::{Easy, List};
    use std::time::Duration;
    const NETWORK: &str = "无法连接中继，请检查地址和网络";
    const INVALID: &str = "邀请码无效、已过期或已用完";
    const RESPONSE: &str = "中继返回的登记信息无效";
    let body = serde_json::json!({"code":code}).to_string();
    let mut raw = Vec::new();
    let mut http = Easy::new();
    let mut send = || -> Result<u32, curl::Error> {
        http.url(&format!("{origin}/v2/invite/redeem"))?;
        http.timeout(Duration::from_secs(10))?;
        http.follow_location(false)?;
        http.proxy("")?;
        let mut headers = List::new();
        headers.append("Content-Type: application/json")?;
        http.http_headers(headers)?;
        http.post_fields_copy(body.as_bytes())?;
        {
            let mut transfer = http.transfer();
            transfer.write_function(|chunk| {
                if raw.len() + chunk.len() > 4096 {
                    return Ok(0);
                }
                raw.extend_from_slice(chunk);
                Ok(chunk.len())
            })?;
            transfer.perform()?;
        }
        http.response_code()
    };
    match send().map_err(|_| NETWORK)? {
        200 => (),
        429 => return Err("请求过于频繁，请稍后再试"),
        400..=499 => return Err(INVALID),
        _ => return Err(NETWORK),
    }
    let data = Json::parse_bytes(&raw).map_err(|_| RESPONSE)?;
    let host = data.str_at("hostId").ok_or(RESPONSE)?;
    if decode(host).map_err(|_| RESPONSE)?.len() != 16
        || !matches!(data.str_at("tier"), Some("vip" | "guest"))
    {
        return Err(RESPONSE);
    }
    let secret = decode(data.str_at("secret").ok_or(RESPONSE)?)
        .map_err(|_| RESPONSE)?
        .try_into()
        .map_err(|_| RESPONSE)?;
    Ok(RelayIdentity {
        origin: origin.to_owned(),
        host: host.to_owned(),
        secret,
    })
}

impl Service {
    pub(super) fn redeem_relay_invite(&mut self, args: &[Json]) -> Json {
        let raw = args
            .first()
            .and_then(Json::as_str)
            .unwrap_or_default()
            .trim();
        let code = args
            .get(1)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .trim();
        let origin = crate::relay_client::canonical_origin(raw);
        #[cfg(test)]
        let origin = origin.or_else(|| {
            let port = raw.strip_prefix("http://127.0.0.1:")?.parse::<u16>().ok()?;
            (port != 0).then(|| format!("http://127.0.0.1:{port}"))
        });
        let Some(origin) = origin else {
            return error_result("请输入有效的 HTTPS 中继地址");
        };
        if code.is_empty()
            || code.len() > 64
            || !code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return error_result("请输入有效的邀请码");
        }
        if self.ensure_mobile().is_none() || self.store.is_none() {
            return error_result("无法读取本机远控设置");
        }
        let identity = match invite_request(&origin, &code.to_ascii_uppercase()) {
            Ok(identity) => identity,
            Err(message) => return error_result(message),
        };
        // Keep the production configuration path HTTPS-only even with a mock transport.
        #[cfg(test)]
        let identity = crate::relay_client::RelayIdentity {
            origin: origin.replacen("http://", "https://", 1),
            ..identity
        };
        if crate::relay_client::replace_identity(self.store.as_ref().unwrap().data_dir(), &identity)
            .is_err()
        {
            return error_result("无法保存中继凭据，请检查数据目录权限");
        }
        let payload = view! { relay_url:identity.origin.as_str() };
        self.relay_identity = Some(identity);
        self.remote_connection(&[Json::from("configure-relay"), payload])
    }

    pub(super) fn remote_connection(&mut self, args: &[Json]) -> Json {
        use crate::mobile_http::Mode;
        let action = args.first().and_then(Json::as_str).unwrap_or("status");
        let data = args.get(1);
        let text = |name| data.and_then(|row| row.str_at(name)).unwrap_or_default();
        if action == "discover-tray" {
            let names = crate::remote_continuity::tray_names();
            return view! { apps: Json::Array(names.into_iter().map(Json::from).collect()) };
        }
        if action == "interfaces" {
            let rows = crate::mobile_adapters::adapters()
                .iter()
                .map(crate::mobile_adapters::Adapter::json)
                .collect();
            return view! { interfaces: Json::Array(rows) };
        }
        if action == "test-private" {
            let result = private_binding(data).and_then(|binding| {
                if self.mobile_listeners.iter().any(|listener| {
                    listener.mode == Mode::Private && listener.address == binding.address.into()
                }) {
                    Ok(())
                } else {
                    binding.listen().map(drop)
                }
            });
            return match result {
                Ok(_) => view! { steps: Json::Array(vec![Json::from("网卡、端口与网段已验证")]) },
                Err(_) => error_result("invalid_or_unavailable_private_route"),
            };
        }
        if action == "test-relay" {
            let raw = text("relay_url");
            let trimmed = if raw.trim().is_empty() && text("profile") == "default" {
                self.default_relay.as_str()
            } else {
                raw.trim()
            };
            if trimmed.is_empty() {
                return view! { error: "请先配置中继地址" };
            }
            let Some(origin) = crate::relay_client::canonical_origin(trimmed) else {
                return view! { error: "请检查 HTTPS 来源及电脑凭据" };
            };
            let identity = self.relay_identity_for(&origin, false);
            #[cfg(windows)]
            let active = self
                .relay_task
                .as_ref()
                .filter(|link| link.origin == origin && link.alive())
                .map(|link| link.client.is_ready());
            #[cfg(not(windows))]
            let active = None;
            return crate::relay_client::probe_relay(
                &origin,
                identity.as_ref(),
                active,
                &*self.ports.http,
            );
        }
        if self.ensure_mobile().is_none() {
            return error_result(if self.mobile_load_retry.is_some() {
                "无法读取已配对设备，请检查当前 Windows 用户及数据目录权限"
            } else {
                "mobile_random_unavailable"
            });
        }
        let now = self.mobile_now();
        // A phone may connect between the panel's last poll and this command.
        if matches!(action, "stop" | "toggle")
            && data.and_then(|row| row.bool_at("confirmedDisconnect")) != Some(true)
            && self
                .mobile
                .as_ref()
                .is_some_and(|mobile| mobile.connected(now))
        {
            return view! { confirmDisconnect: true };
        }
        if action == "pair"
            && text("mode") == "relay"
            && self.mobile.as_ref().is_some_and(|mobile| mobile.enabled)
        {
            #[cfg(windows)]
            self.ensure_relay_attached();
        }
        let mut error = "";
        let mut persist_state = false;
        let mut attach_relay = false;
        let mut restore_routes = false;
        if matches!(action, "pair" | "clear")
            && matches!(text("mode"), "relay" | "wifi" | "tailscale")
            && data.and_then(|d| d.bool_at("automatic")) != Some(true)
        {
            self.preferred_route = text("mode").into();
            persist_state = true;
        }
        {
            let mobile = self.mobile.as_mut().unwrap();
            #[cfg(windows)]
            if matches!(action, "pair" | "close" | "clear" | "toggle") {
                if let Some(task) = self.relay_task.as_mut() {
                    task.pair_ack = None;
                }
            }
            if matches!(action, "pair" | "merge" | "rename" | "revoke" | "unbind") {
                mobile.expire(now);
            }
            match action {
                "status" => (),
                "configure-continuity" => {
                    if let Some(settings) = data.and_then(crate::remote_continuity::Settings::parse)
                    {
                        let saved = self
                            .store
                            .as_ref()
                            .is_some_and(|store| settings.save(store));
                        if saved {
                            self.remote_continuity.replace(settings);
                        } else {
                            error = "无法保存远控设置";
                        }
                    } else {
                        error = "请检查应用白名单（每项最多 16 个应用）";
                    }
                }
                "auto-path" => {
                    if let Some(value) = data.and_then(|v| v.bool_at("enabled")) {
                        self.auto_path = value;
                        persist_state = true;
                    } else {
                        error = "invalid_auto_path";
                    }
                }
                "recheck" => {
                    if mobile.enabled {
                        restore_routes = true;
                    }
                }
                "enter" => {
                    mobile.enabled = true;
                    restore_routes = true;
                    persist_state = true;
                }
                "close" | "clear" => {
                    mobile.cancel();
                    self.mobile_pair = None;
                }
                "toggle" => {
                    mobile.enabled = !mobile.enabled;
                    mobile.cancel();
                    mobile.revoke_control();
                    self.mobile_pair = None;
                    if !mobile.enabled {
                        self.mobile_listeners.clear();
                        self.wifi_adapter = None;
                        self.mobile_started = false;
                        #[cfg(windows)]
                        {
                            self.relay_task = None;
                            self.relay_retry_at = None;
                        }
                    } else {
                        restore_routes = true;
                    }
                    persist_state = true;
                }
                "stop" => mobile.stop_control(),
                "pair" => {
                    mobile.cancel();
                    self.mobile_pair = None;
                    #[cfg(windows)]
                    if text("mode") == "relay" {
                        let waiting = mobile.enabled
                            && !self.mobile_relay.is_empty()
                            && !self
                                .relay_task
                                .as_ref()
                                .is_some_and(|task| task.alive() && task.client.is_ready());
                        let issuing = waiting
                            || mobile.available()
                                && self
                                    .relay_task
                                    .as_mut()
                                    .is_some_and(|link| link.pair(mobile, now).is_ok());
                        if !issuing {
                            error = "route_unavailable";
                        }
                    }
                    if let Some(listener) = self
                        .mobile_listeners
                        .iter()
                        .find(|listener| listener.mode.name() == text("mode"))
                    {
                        if let Some(secret) =
                            mobile.issue(listener.mode, &listener.origin, None, now)
                        {
                            let url = format!("{}/#pair={secret}", listener.origin);
                            let Some(qr) = crate::relay_client::pairing_qr(&url) else {
                                mobile.cancel();
                                return error_result("qr_unavailable");
                            };
                            self.mobile_pair = Some(view! {
                                mode: listener.mode.name(), url: url, qr: qr,
                                expiresAt: Json::Int(now.saturating_add(120) as i64),
                            });
                        }
                    }
                    if !text("deviceId").is_empty()
                        && mobile.pairing()
                        && !mobile.target_ticket(text("deviceId"))
                    {
                        mobile.cancel();
                        self.mobile_pair = None;
                        error = "invalid_device";
                    } else if self.mobile_pair.is_none()
                        && (text("mode") != "relay" || !cfg!(windows))
                    {
                        error = "route_unavailable";
                    }
                }
                "allow" | "deny" => {
                    if !mobile.decide_for(
                        text("id"),
                        action == "allow",
                        data.and_then(|v| v.bool_at("write")).unwrap_or(true),
                        text("deviceId"),
                        now,
                    ) {
                        error = "pairing_unavailable";
                    }
                }
                "rename" => {
                    if !mobile.rename(text("deviceId"), text("name")) {
                        error = "invalid_device";
                    }
                }
                "merge" => {
                    if !mobile.merge(text("sourceId"), text("deviceId")) {
                        error = "invalid_device";
                    }
                }
                "revoke" | "unbind" => {
                    let ok = if action == "unbind" {
                        mobile.remove_grants(text("deviceId"), Some(text("grantId")))
                    } else {
                        mobile.revoke_mode(text("deviceId"), text("mode"))
                    };
                    if !ok {
                        error = if mobile.removal_pending() {
                            "设备已断开，移除尚未保存，请重试后再重启"
                        } else {
                            "invalid_device"
                        };
                    }
                }
                "configure-relay" => {
                    let url = if text("profile") == "default" {
                        self.default_relay.as_str()
                    } else {
                        text("relay_url").trim().trim_end_matches('/')
                    };
                    if url.is_empty() {
                        self.mobile_relay.clear();
                        self.relay_identity = None;
                        #[cfg(windows)]
                        {
                            self.relay_task = None;
                            self.relay_retry_at = None;
                        }
                        mobile.revoke_control();
                        mobile.cancel();
                        self.mobile_pair = None;
                        persist_state = true;
                    } else if let Some(origin) = crate::relay_client::canonical_origin(url) {
                        if relay_identity_in(
                            self.store.as_ref(),
                            &mut self.relay_identity,
                            &origin,
                            true,
                        )
                        .is_some()
                        {
                            self.mobile_relay = origin;
                            #[cfg(windows)]
                            {
                                self.relay_task = None;
                                self.relay_retry_at = None;
                            }
                            mobile.revoke_control();
                            mobile.cancel();
                            self.mobile_pair = None;
                            persist_state = true;
                            attach_relay = true;
                        } else {
                            error = "invalid_relay_url";
                        }
                    } else {
                        error = "invalid_relay_url";
                    }
                }
                "configure-private" if self.mobile_private.is_none() && text("id").is_empty() => (),
                "configure-private" => {
                    let result = if text("id").is_empty() {
                        self.mobile_listeners
                            .retain(|route| route.mode != Mode::Private);
                        Ok((None, true))
                    } else {
                        private_binding(data).and_then(|binding| {
                            let changed = if mobile.enabled {
                                binding.install(&mut self.mobile_listeners)?
                            } else {
                                binding.listen()?;
                                false
                            };
                            Ok((data.cloned(), changed))
                        })
                    };
                    match result {
                        Ok((config, changed)) => {
                            if changed {
                                mobile.cancel_mode(Mode::Private);
                                mobile.revoke_route(Mode::Private);
                                if self.mobile_pair.as_ref().and_then(|row| row.str_at("mode"))
                                    == Some("tailscale")
                                {
                                    self.mobile_pair = None;
                                }
                            }
                            self.mobile_private = config;
                            persist_state = true;
                        }
                        Err(_) => error = "invalid_or_unavailable_private_route",
                    }
                }
                _ => error = "unknown_remote_action",
            }
        }
        self.mobile_enabled = self.mobile.as_ref().is_some_and(|mobile| mobile.enabled);
        if restore_routes && self.mobile_enabled {
            self.mobile_started = false;
            self.restore_mobile_routes();
        } else if attach_relay && self.mobile_enabled && !self.mobile_relay.is_empty() {
            #[cfg(windows)]
            self.ensure_relay_attached();
        }
        if persist_state {
            self.mobile_save_retry = self
                .save_mobile_state()
                .err()
                .map(|_| std::time::Instant::now() + std::time::Duration::from_secs(10));
        }
        if self.mobile_save_retry.is_some() {
            error = "远程连接设置尚未保存，正在重试，请勿重启";
        }
        let registration = self.relay_registration();
        let (enabled, pending, devices, relay_ready, relay_issuing) = {
            let mobile = self.mobile.as_mut().unwrap();
            if self
                .mobile_pair
                .as_ref()
                .and_then(|row| row.int_at("expiresAt"))
                .is_some_and(|end| end <= now as i64)
                || !mobile.pairing()
            {
                self.mobile_pair = None;
            }
            #[cfg(windows)]
            let (relay_ready, relay_issuing) =
                self.relay_task.as_ref().map_or((false, false), |link| {
                    (
                        link.client.is_ready(),
                        link.pair_ack
                            .as_ref()
                            .is_some_and(|(slot, _)| mobile.awaiting_relay(slot, now)),
                    )
                });
            #[cfg(not(windows))]
            let (relay_ready, relay_issuing) = (false, false);
            (
                mobile.enabled,
                mobile.pending(now),
                mobile.devices(now),
                relay_ready,
                relay_issuing,
            )
        };
        #[cfg(windows)]
        let connecting = self.relay_task.as_ref().is_some_and(|task| task.alive());
        #[cfg(not(windows))]
        let connecting = false;
        let preferred_mode = if matches!(
            self.preferred_route.as_str(),
            "relay" | "wifi" | "tailscale"
        ) {
            self.preferred_route.as_str()
        } else if !self.mobile_relay.is_empty() {
            "relay"
        } else {
            self.mobile_listeners
                .first()
                .map_or("wifi", |listener| listener.mode.name())
        };
        let ready = |mode: Mode| {
            self.mobile_listeners
                .iter()
                .any(|listener| listener.mode == mode)
        };
        let pair = self.mobile_pair.clone().unwrap_or(Json::Null);
        let availability = |active| if active { "ready" } else { "unavailable" };
        let relay_status = if relay_ready {
            "ready"
        } else if connecting {
            "relay_connecting"
        } else if self.mobile_relay.is_empty() {
            "relay_empty"
        } else {
            "relay_offline"
        };
        view! {
            enabled: enabled, desktop: if enabled { "connected" } else { "paused" },
            preferred_mode: preferred_mode, auto_path: self.auto_path,
            private_direct: self.auto_path && self.mobile_private.is_none() && self.private_video_ip.is_some(),
            routes: view! {
                wifi: availability(ready(Mode::Wifi)),
                tailscale: availability(self.mobile_private.is_some() && ready(Mode::Private)),
                relay: relay_status,
            },
            private: self.mobile_private.clone().unwrap_or(Json::Null),
            relay_url: self.mobile_relay.as_str(), default_relay: !self.default_relay.is_empty(),
            using_default: !self.mobile_relay.is_empty() && self.mobile_relay == self.default_relay,
            registration: registration, issuing: relay_issuing,
            pair: pair, pending: pending, devices: devices, sharing: Json::Null,
            alert: false, error: error, stopSave: "",
            pairingReady: enabled && (!self.mobile_listeners.is_empty() || relay_ready),
            deviceManagementReady: true, continuitySettings: self.remote_continuity.settings().json(),
        }
    }
}

#[cfg(test)]
mod invite_tests {
    use super::*;
    use crate::relay_client::{encode, identity_path, load_identity};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn redeem_relay_invite_rejects_unsafe_origins_and_empty_code() {
        let mut service = Service::new();
        for origin in [
            "http://example.invalid",
            "https://user@example.invalid",
            "https://example.invalid/path",
            "http://127.0.0.1:1@evil.invalid",
        ] {
            let result = service.redeem_relay_invite(&[Json::from(origin), Json::from("private")]);
            assert!(result.str_at("error").unwrap().contains("HTTPS"));
        }
        assert_eq!(
            service
                .redeem_relay_invite(&[Json::from("https://example.invalid"), Json::from(" ")])
                .bool_at("ok"),
            Some(false)
        );
    }

    #[test]
    fn redeem_relay_invite_http_and_protected_storage() {
        let root = std::env::temp_dir().join(format!("nx-invite-{}", nx_vault::random_hex(8)));
        let store = Store::new(root.join("store"), root.join("codex")).unwrap();
        store.ensure_layout().unwrap();
        let mut service = Service::new().with_store(store.clone());
        let secret = encode(&[9; 32]);
        let host = encode(&[3; 16]);
        let code = "NX-ABCD-EFGH-JKLM-NPQR";
        for (status, expected) in [(403, "无效"), (429, "频繁"), (302, "无法连接"), (200, "")]
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let origin = format!("https://{addr}");
            let body = if status == 200 {
                serde_json::json!({"hostId":host,"secret":secret,"tier":"guest"}).to_string()
            } else {
                format!("{secret} {code}")
            };
            let mock = std::thread::spawn(move || {
                let (mut conn, _) = listener.accept().unwrap();
                conn.set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 1024];
                while !request.ends_with(b"}") {
                    let n = conn.read(&mut buf).unwrap();
                    assert!(n > 0 && request.len() < 4096);
                    request.extend_from_slice(&buf[..n]);
                }
                assert!(request.starts_with(b"POST /v2/invite/redeem HTTP/"));
                assert!(request.ends_with(format!(r#"{{"code":"{code}"}}"#).as_bytes()));
                write!(conn,"HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            });
            let result = service
                .dispatch(
                    "redeem_relay_invite",
                    &[Json::from(format!("http://{addr}")), Json::from(code)],
                )
                .unwrap();
            mock.join().unwrap();
            let output = result.to_compact().unwrap();
            assert!(!output.contains(code) && !output.contains(&secret));
            let path = identity_path(store.data_dir(), &origin);
            if status == 200 {
                assert_eq!(result.str_at("relay_url"), Some(origin.as_str()));
                assert_eq!(load_identity(store.data_dir(), &origin).unwrap().host, host);
                assert_eq!(
                    load_identity(store.data_dir(), &origin).unwrap().secret,
                    [9; 32]
                );
                let raw = std::fs::read(path).unwrap();
                assert!(!raw.windows(secret.len()).any(|s| s == secret.as_bytes()));
            } else {
                assert!(result.str_at("error").unwrap().contains(expected));
                assert!(!path.exists());
            }
        }
        drop(service);
        std::fs::remove_dir_all(root).unwrap();
    }
}
