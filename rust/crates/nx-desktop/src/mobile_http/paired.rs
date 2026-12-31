//! Durable device grants. Tickets, CSRF tokens, challenges and input leases
//! belong to one process and are never part of the encrypted document.
use super::*;
use crate::relay_client::{bounded_read, decode, encode, Slot};
use nx_vault::{atomic, credential};
use std::path::{Path, PathBuf};

const LIMIT_BYTES: u64 = 512 * 1024;

pub(super) struct Store {
    path: PathBuf,
    digest: Option<[u8; 32]>,
    retry_at: u64,
}

fn read(path: &Path) -> Option<Option<Vec<u8>>> {
    atomic::assert_safe_path(path).ok()?;
    if !path.try_exists().ok()? {
        return Some(None);
    }
    Some(Some(bounded_read(path, LIMIT_BYTES)?))
}

impl Session {
    fn document(&self, digest: &[u8; 32]) -> Json {
        Json::object([
            ("digest", Json::from(encode(digest))),
            ("device", Json::from(self.id.as_str())),
            ("device_id", self.device_id.as_str().into()),
            ("browser", self.browser.as_str().into()),
            ("name", Json::from(self.name.as_str())),
            (
                "mode",
                Json::from(if self.mode == Mode::Proxy {
                    "proxy"
                } else {
                    self.mode.name()
                }),
            ),
            ("scope", Json::from(self.scope.as_str())),
            ("write", Json::Bool(self.write)),
            ("ledger", self.ledger.into()),
            ("end", Json::Int(self.end as i64)),
            ("seen", Json::Int(self.seen as i64)),
            ("relay", self.relay.clone().unwrap_or(Json::Null)),
            (
                "receipt",
                self.receipt.as_ref().map_or(Json::Null, |receipt| {
                    Json::object([
                        ("id", Json::from(receipt.id.as_str())),
                        ("ticket", Json::from(receipt.ticket.as_str())),
                        ("proof", Json::from(receipt.proof.as_str())),
                        ("secret", Json::from(receipt.secret.as_str())),
                        ("until", Json::Int(receipt.until as i64)),
                    ])
                }),
            ),
        ])
    }
    fn restore(row: &Json) -> Option<([u8; 32], Self)> {
        let digest = decode(row.str_at("digest")?).ok()?.try_into().ok()?;
        let id = row.str_at("device")?;
        let name = row.str_at("name")?;
        // A legacy grant is always its own device, including identical names.
        let device_id = match row.get("device_id") {
            None => id,
            Some(value) => value.as_str()?,
        };
        let browser = row.str_at("browser").unwrap_or("");
        if decode(device_id).ok()?.len() != 32
            || browser.len() > 64
            || browser.chars().any(char::is_control)
        {
            return None;
        }
        let scope = row.str_at("scope")?;
        if decode(id).ok()?.len() != 32
            || name.is_empty()
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
            || scope.is_empty()
            || scope.len() > 512
        {
            return None;
        }
        let mode = match row.str_at("mode")? {
            "wifi" => Mode::Wifi,
            "tailscale" => Mode::Private,
            "proxy" => Mode::Proxy,
            "relay" => Mode::Relay,
            _ => return None,
        };
        let relay = if mode == Mode::Relay {
            Some(Slot::restore(scope, row.get("relay")?)?.pairing_data())
        } else {
            None
        };
        let seen = u64::try_from(row.int_at("seen")?).ok()?;
        let end = u64::try_from(row.int_at("end")?).ok()?;
        if end <= seen || end - seen > MAX_AGE {
            return None;
        }
        let receipt = match row.get("receipt") {
            None | Some(Json::Null) => None,
            Some(row) => {
                let id = row.str_at("id")?;
                let ticket = row.str_at("ticket")?;
                let proof = row.str_at("proof")?;
                let secret = row.str_at("secret")?;
                let until = u64::try_from(row.int_at("until")?).ok()?;
                if decode(id).ok()?.len() != 8
                    || decode(secret).ok()?.len() != 32
                    || sha256(secret.as_bytes()) != digest
                    || [ticket, proof].iter().any(|hash| {
                        hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                    || until > end
                {
                    return None;
                }
                Some(PairReceipt {
                    id: id.into(),
                    ticket: ticket.into(),
                    proof: proof.into(),
                    secret: secret.into(),
                    until,
                })
            }
        };
        Some((
            digest,
            Self {
                id: id.into(),
                name: name.into(),
                device_id: device_id.into(),
                browser: browser.into(),
                scope: scope.into(),
                mode,
                relay,
                csrf: token::<32>()?,
                write: row.bool_at("write")?,
                ledger: row.bool_at("ledger").unwrap_or(false),
                end,
                seen,
                saved_seen: seen,
                results: VecDeque::new(),
                channels: BTreeMap::new(),
                competing_control: Default::default(),
                competing_frames: Default::default(),
                receipt,
            },
        ))
    }
}

impl Session {
    fn active_path(&self) -> Option<(bool, &'static str, &'static str)> {
        for lease in self
            .channels
            .get("control")
            .into_iter()
            .chain([&self.competing_control])
            .filter_map(Weak::upgrade)
            .filter(|l| l.live())
        {
            match lease
                .direct_private
                .load(std::sync::atomic::Ordering::Acquire)
            {
                1 => return Some((true, "lan", "webrtc")),
                2 => return Some((true, "private", "webrtc")),
                _ => return Some((true, self.mode.route(), self.transport())),
            }
        }
        self.connected()
            .then(|| (false, self.mode.route(), self.transport()))
    }
    fn transport(&self) -> &'static str {
        match self.mode {
            Mode::Relay => "relay",
            Mode::Proxy => "https",
            _ => "http",
        }
    }
}

impl Mobile {
    pub fn devices(&mut self, now: u64) -> Json {
        self.expire(now);
        let mut groups = BTreeMap::<&str, Vec<&Session>>::new();
        for row in self.sessions.values() {
            groups.entry(&row.device_id).or_default().push(row);
        }
        let rows = groups.into_iter().map(|(device_id, mut grants)| {
            grants.sort_by_key(|r| (r.mode.route(), &r.id));
            let mut bound = Vec::new();
            let mut paths = Vec::new();
            let mut primary = grants[0];
            let mut active = None;
            for row in grants {
                let route = Json::from(row.mode.route());
                if bound.last() != Some(&route) {
                    bound.push(route.clone());
                }
                let path = row.active_path();
                if (path.map(|p| p.0), row.seen)
                    > (active.map(|p: (bool, &str, &str)| p.0), primary.seen)
                {
                    primary = row;
                    active = path;
                }
                paths.push(Json::object([
                    ("id", row.id.as_str().into()),
                    ("route", route),
                    ("browser", row.browser.as_str().into()),
                    ("write", row.write.into()),
                    ("ledger", row.ledger.into()),
                    ("live", path.is_some().into()),
                    ("active_route", path.map_or(Json::Null, |p| p.1.into())),
                    ("active_transport", path.map_or(Json::Null, |p| p.2.into())),
                ]));
            }
            // Legacy scalar fields describe just the selected grant. Never combine privileges.
            Json::object([
                ("id", device_id.into()),
                ("device_id", device_id.into()),
                ("name", primary.name.as_str().into()),
                ("mode", primary.mode.name().into()),
                ("browser", primary.browser.as_str().into()),
                ("write", primary.write.into()),
                ("ledger", primary.ledger.into()),
                ("live", active.is_some().into()),
                ("retry", false.into()),
                ("bound_routes", Json::Array(bound)),
                ("grants", Json::Array(paths)),
                (
                    "active_grant",
                    active.map_or(Json::Null, |_| primary.id.as_str().into()),
                ),
                ("active_route", active.map_or(Json::Null, |p| p.1.into())),
                (
                    "active_transport",
                    active.map_or(Json::Null, |p| p.2.into()),
                ),
            ])
        });
        Json::Array(
            rows.chain(self.pending_removals.values().cloned())
                .collect(),
        )
    }

    pub fn rename(&mut self, id: &str, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return false;
        }
        self.regroup(id, id, name)
    }
    pub(crate) fn merge(&mut self, source: &str, target: &str) -> bool {
        if source == target {
            return false;
        }
        let Some(name) = self
            .sessions
            .values()
            .find(|r| r.device_id == target)
            .map(|r| r.name.clone())
        else {
            return false;
        };
        self.regroup(source, target, &name)
    }
    fn regroup(&mut self, source: &str, target: &str, name: &str) -> bool {
        let mut old = Vec::new();
        for (key, row) in self
            .sessions
            .iter_mut()
            .filter(|(_, r)| r.device_id == source)
        {
            old.push((*key, std::mem::replace(&mut row.name, name.into())));
            row.device_id = target.into();
        }
        if old.is_empty() {
            return false;
        }
        if self.save_devices() {
            self.cancel_missing_target();
            return true;
        }
        for (key, name) in old {
            let row = self.sessions.get_mut(&key).unwrap();
            row.name = name;
            row.device_id = source.into();
        }
        false
    }
    pub(super) fn cancel_missing_target(&mut self) {
        if self
            .ticket
            .as_ref()
            .and_then(|t| t.target.as_ref())
            .is_some_and(|id| !self.sessions.values().any(|r| &r.device_id == id))
        {
            self.cancel();
        }
    }
    pub(crate) fn removal_pending(&self) -> bool {
        !self.pending_removals.is_empty()
    }
    pub fn revoke(&mut self, id: &str) -> bool {
        self.remove_grants(id, None)
    }
    pub(crate) fn remove_grants(&mut self, id: &str, grant: Option<&str>) -> bool {
        self.remove_matching(id, grant, None)
    }
    pub(crate) fn revoke_mode(&mut self, id: &str, mode: &str) -> bool {
        self.remove_matching(id, None, Some(mode))
    }
    fn remove_matching(&mut self, id: &str, grant: Option<&str>, mode: Option<&str>) -> bool {
        if grant.is_none()
            && self
                .pending_removals
                .get(id)
                .is_some_and(|row| mode.is_none_or(|key| row.str_at("mode") == Some(key)))
        {
            return self.save_devices();
        }
        let matches = |row: &Session| {
            row.device_id == id
                && grant.is_none_or(|key| key == row.id)
                && mode.is_none_or(|key| key == row.mode.name())
        };
        let Some(row) = self.sessions.values().find(|r| matches(r)) else {
            return false;
        };
        let name = row.name.clone();
        let retry = match (grant, mode) {
            (Some(g), _) => format!("retry-{g}"),
            (_, Some(key)) => format!("retry-{key}-{id}"),
            _ => id.to_owned(),
        };
        let mode = row.mode.name();
        // Dropping just these grants revokes their leases. Keep unrelated sessions alive.
        self.sessions.retain(|_, r| !matches(r));
        self.cancel_missing_target();
        self.uploads
            .expire(0, |key| self.sessions.contains_key(key));
        if let Ok(mut hub) = self.notice_hub.lock() {
            hub.retain_devices(|owner| self.sessions.values().any(|s| s.id == owner && s.write));
        }
        if let Some(media) = &self.media {
            media.revoke_expired();
        }
        if self.save_devices() {
            return true;
        }
        // Do not revive withdrawn grants, even if disk persistence failed.
        self.pending_removals.insert(
            retry.clone(),
            Json::object([
                ("id", retry.into()),
                ("name", name.into()),
                ("mode", mode.into()),
                ("live", false.into()),
                ("retry", true.into()),
            ]),
        );
        false
    }

    #[cfg(windows)]
    pub fn load_devices(&mut self, dir: &Path, now: u64) -> io::Result<()> {
        self.load_grants(dir, now)
            .ok_or_else(|| io::ErrorKind::InvalidData.into())
    }
    #[cfg(windows)]
    fn load_grants(&mut self, dir: &Path, now: u64) -> Option<()> {
        if self.paired.is_some() || !self.sessions.is_empty() {
            return None;
        }
        let path = dir.join("mobile-paired.dat");
        let raw = read(&path)?;
        let mut rows = BTreeMap::new();
        if let Some(data) = raw.as_deref() {
            if Json::parse_bytes(data).ok()?.int_at(credential::FORMAT_KEY) != Some(1) {
                return None;
            }
            let decoded = credential::decode_credential_bytes(data).ok()?;
            let doc = Json::parse_bytes(&decoded).ok()?;
            if doc.str_at("schema") != Some("nx-mobile-grants-v1") {
                return None;
            }
            if let Some(key) = doc.get("referenceKey") {
                self.key = decode(key.as_str()?).ok()?.try_into().ok()?;
            }
            let devices = doc.get("devices")?.as_array()?;
            if devices.len() > 64 {
                return None;
            }
            for entry in devices {
                let (digest, row) = Session::restore(entry)?;
                if now >= row.end || now.saturating_sub(row.seen) >= IDLE {
                    continue;
                }
                if rows.values().any(|s: &Session| {
                    s.id == row.id
                        || (s.mode == Mode::Relay
                            && row.mode == Mode::Relay
                            && s.scope == row.scope)
                }) || rows.insert(digest, row).is_some()
                {
                    return None;
                }
            }
        }
        self.paired = Some(Store {
            path,
            digest: raw.as_deref().map(sha256),
            retry_at: 0,
        });
        self.sessions = rows;
        Some(())
    }
    fn commit(&mut self) -> Option<()> {
        let Some(store) = self.paired.as_mut() else {
            return Some(());
        };
        // A process that was still shutting down during an update must not
        // overwrite a newer grant or bring back a removed phone.
        let _lock = atomic::exclusive_file_lock(&store.path.with_extension("lock")).ok()?;
        if read(&store.path)?.as_deref().map(sha256) != store.digest {
            return None;
        }
        let doc = Json::object([
            ("schema", Json::from("nx-mobile-grants-v1")),
            ("referenceKey", encode(&self.key).into()),
            (
                "devices",
                Json::Array(
                    self.sessions
                        .iter()
                        .map(|(key, row)| row.document(key))
                        .collect(),
                ),
            ),
        ])
        .to_bytes()
        .ok()?;
        let encoded = credential::encode_credential_bytes(&doc).ok()?;
        if encoded.len() as u64 > LIMIT_BYTES {
            return None;
        }
        match atomic::atomic_replace(&store.path, &encoded, true) {
            Ok(()) | Err(nx_vault::Error::CommittedAcl(_)) => {}
            Err(_) => return None,
        }
        self.pending_removals.clear();
        store.digest = Some(sha256(&encoded));
        for row in self.sessions.values_mut() {
            row.saved_seen = row.seen;
        }
        Some(())
    }
    pub(super) fn save_devices(&mut self) -> bool {
        self.commit().is_some()
    }
    pub(super) fn checkpoint(&mut self, now: u64) {
        if self.paired.as_ref().is_some_and(|s| now >= s.retry_at)
            && (self.removal_pending()
                || self
                    .sessions
                    .values()
                    .any(|row| row.seen.saturating_sub(row.saved_seen) >= 3600))
            && !self.save_devices()
        {
            if let Some(s) = self.paired.as_mut() {
                s.retry_at = now.saturating_add(60);
            }
        }
    }
    #[cfg(windows)]
    pub fn saved_slots(&self, origin: &str, host: &str, now: u64) -> Vec<(Slot, u32)> {
        self.sessions
            .values()
            .filter_map(|s| {
                let end = s.end.min(s.seen.saturating_add(IDLE));
                if end <= now {
                    return None;
                }
                let slot = Slot::restore(&s.scope, s.relay.as_ref()?)?;
                (slot.base() == format!("{origin}/h/{host}/{}/", s.scope))
                    .then_some((slot, (end - now).min(28800) as u32))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct NoDesktop;
    impl Desktop for NoDesktop {
        fn snapshot(&mut self) -> Json {
            panic!()
        }
        fn switch(&mut self, _: &str) -> Json {
            panic!()
        }
        fn set_resume(&mut self, _: bool) -> Option<bool> {
            panic!()
        }
    }
    #[test]
    fn browser_precedence_and_model_fallback() {
        for (ua, device, browser) in [
            (
                "Android HarmonyOS Chrome Safari HuaweiBrowser MicroMessenger",
                "鸿蒙手机",
                "微信",
            ),
            (
                "Android Chrome HuaweiBrowser Safari",
                "鸿蒙手机",
                "华为浏览器",
            ),
            ("iPhone CriOS Safari EdgiOS/1", "iPhone", "Edge"),
            ("iPad FxiOS Safari", "iPad", "Firefox"),
            ("Windows Chrome Safari", "Windows", "Chrome"),
            ("Macintosh Safari", "Mac", "Safari"),
            ("Android \"Chromium\"\n\"Pixel 9\"", "Pixel 9", "Chrome"),
            ("Android\n\"<b>\"", "Android", ""),
        ] {
            assert_eq!(client_label(ua), (device.into(), browser));
        }
    }

    #[test]
    fn explicit_grouping_never_shares_authority_and_active_transport_follows_control() {
        let mut mobile = Mobile::new([1; 32]);
        mobile.enabled = true;
        let grant = |mobile: &mut Mobile,
                     mode: Mode,
                     scope: &str,
                     target: &str,
                     choose: &str,
                     write: bool| {
            let ticket = mobile
                .issue(mode, scope, (mode == Mode::Relay).then(|| scope.into()), 10)
                .unwrap();
            if !target.is_empty() {
                assert!(mobile.target_ticket(target));
            }
            let call = |m: &mut Mobile, data: &Json| {
                m.pair(
                    &Dispatch {
                        mode,
                        origin: scope,
                        path: "/v2/pair",
                        post: true,
                        data,
                        secret: None,
                        csrf: None,
                        peer: scope,
                        ua: "Android Chrome",
                    },
                    10,
                    None,
                )
            };
            let pending = call(mobile, &Json::object([("ticket", ticket.into())]));
            let poll = Json::parse_bytes(&pending.body).unwrap();
            let request = poll.str_at("id").unwrap();
            assert!(!mobile.decide_for(request, true, true, "missing", 10));
            assert!(mobile.decide_for(request, true, write, choose, 10));
            assert!(!mobile.decide(request, true, !write, 10));
            let secret = call(mobile, &poll).secret.unwrap();
            let id = mobile.sessions[&sha256(secret.as_bytes())].id.clone();
            (id, secret)
        };
        let (phone, lan) = grant(&mut mobile, Mode::Wifi, "lan", "", "", false);
        let (legacy, _) = grant(&mut mobile, Mode::Private, "private", "", "", true);
        assert_eq!(mobile.devices(10).as_array().unwrap().len(), 2);
        assert!(mobile.rename(&phone, "90pro"));
        let (cloud, secret) = grant(&mut mobile, Mode::Relay, "slot", &phone, "", true);
        let (extra, _) = grant(&mut mobile, Mode::Wifi, "other", "", &phone, false);
        assert!(!mobile.remove_grants(&legacy, Some(&extra)));
        assert!(mobile.merge(&legacy, &phone));
        assert!(!mobile.merge(&legacy, &phone));
        let control = mobile
            .reserve_channel(Mode::Relay, "slot", &secret, "control", 11)
            .unwrap();
        let view = |mobile: &mut Mobile| {
            let rows = mobile.devices(11);
            let rows = rows.as_array().unwrap();
            assert_eq!(rows.len(), 1);
            rows[0].clone()
        };
        let row = view(&mut mobile);
        assert_eq!(row.str_at("name"), Some("90pro"));
        assert_eq!(row.str_at("active_route"), Some("cloud"));
        assert_eq!(
            row.get("bound_routes").unwrap().as_array().unwrap().len(),
            3
        );
        assert_eq!(row.get("grants").unwrap().as_array().unwrap().len(), 4);
        control.direct_lane(false);
        assert_eq!(view(&mut mobile).str_at("active_route"), Some("lan"));
        assert_eq!(view(&mut mobile).str_at("active_transport"), Some("webrtc"));
        control.direct_lane(true);
        assert_eq!(view(&mut mobile).str_at("active_route"), Some("private"));
        let readonly = mobile
            .reserve_channel(Mode::Wifi, "lan", &lan, "control", 11)
            .unwrap();
        assert!(!readonly.write);
        let snapshot = view(&mut mobile);
        let relay = snapshot
            .get("grants")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g.str_at("id") == Some(&cloud))
            .unwrap();
        assert_eq!(relay.str_at("route"), Some("cloud"));
        assert_eq!(relay.str_at("active_route"), Some("private"));
        assert_eq!(relay.str_at("active_transport"), Some("webrtc"));
        assert!(!mobile.revoke_mode(&phone, ""));
        assert!(mobile.revoke_mode(&phone, "relay"));
        assert!(!mobile.revoke_mode(&phone, "relay"));
        assert!(!control.live() && readonly.live());
        assert_eq!(view(&mut mobile).bool_at("write"), Some(false));
        let row = mobile.sessions.values().find(|r| r.id == legacy).unwrap();
        assert!(Session::restore(&row.document(&[0; 32])).is_none()); // Receipt digest must still match.
        for (key, row) in &mobile.sessions {
            let (_, restored) = Session::restore(&row.document(key)).unwrap();
            assert_eq!(restored.device_id, phone);
            assert_eq!(restored.write, row.write);
            assert_eq!(restored.browser, "Chrome");
        }
        assert!(mobile.revoke_mode(&phone, "wifi"));
        assert!(!readonly.live());
        assert_eq!(mobile.sessions.len(), 1);
        assert_eq!(view(&mut mobile).str_at("mode"), Some("tailscale"));
        mobile.issue(Mode::Wifi, "lan", None, 12).unwrap();
        assert!(mobile.target_ticket(&phone));
        assert!(!mobile.target_ticket(&phone));
        assert!(mobile.revoke(&phone));
        assert!(!mobile.pairing() && !readonly.live() && mobile.sessions.is_empty());
    }

    #[test]
    fn pairing_replays_one_grant_across_tabs_delivery_loss_and_restore() {
        let origin = "http://127.0.0.1:8767";
        let mut mobile = Mobile::new([1; 32]);
        mobile.enabled = true;
        let ticket = mobile.issue(Mode::Wifi, origin, None, 1).unwrap();
        let begin = Json::object([
            ("ticket", Json::from(ticket)),
            ("proof", Json::from("a".repeat(64))),
        ]);
        let call = |mobile: &mut Mobile, data: &Json, secret: Option<&str>, now| {
            dispatch(
                mobile,
                &mut NoDesktop,
                Dispatch {
                    mode: Mode::Wifi,
                    origin,
                    path: "/v2/pair",
                    post: true,
                    data,
                    secret,
                    csrf: None,
                    peer: "fixture",
                    ua: "Android",
                },
                now,
            )
        };
        let first = call(&mut mobile, &begin, None, 2);
        assert_eq!(first.code, 202);
        let poll = Json::parse_bytes(&first.body).unwrap();
        assert_eq!(call(&mut mobile, &begin, None, 3).body, first.body);
        assert_eq!(mobile.pending.len(), 1);
        assert!(mobile.decide(poll.str_at("id").unwrap(), true, false, 4));
        let delivered = call(&mut mobile, &poll, None, 5);
        assert_eq!(delivered.code, 200);
        assert_eq!(call(&mut mobile, &poll, None, 6).secret, delivered.secret);
        assert_eq!(call(&mut mobile, &begin, None, 7).secret, delivered.secret);
        assert_eq!(mobile.sessions.len(), 1);
        let (digest, row) = mobile.sessions.first_key_value().unwrap();
        let document = row.document(digest);
        let (digest, restored) = Session::restore(&document).unwrap();
        let id = restored.id.clone();
        assert!(!restored.write);
        assert!(restored.ledger);
        mobile.sessions = BTreeMap::from([(digest, restored)]);
        assert_eq!(call(&mut mobile, &poll, None, 8).secret, delivered.secret);
        let secret = delivered.secret.as_deref().unwrap();
        assert_eq!(call(&mut mobile, &object(), Some(secret), 9).code, 200);
        let other_port = Dispatch {
            mode: Mode::Wifi,
            origin: "http://127.0.0.1:8768",
            path: "/v2/session",
            post: false,
            data: &Json::Null,
            secret: Some(secret),
            csrf: None,
            peer: "fixture",
            ua: "",
        };
        assert_eq!(
            dispatch(&mut mobile, &mut NoDesktop, other_port, 10).code,
            200
        );
        assert_eq!(mobile.sessions.len(), 1);
        assert!(mobile.revoke(&id));
        assert_eq!(call(&mut mobile, &poll, None, 11).code, 403);
    }

    #[test]
    fn legacy_grant_without_receipt_keeps_the_same_identity_and_scope() {
        let token = token::<32>().unwrap();
        let mut legacy = Json::object([
            ("digest", Json::from(encode(&sha256(token.as_bytes())))),
            ("device", Json::from(&*token)),
            ("name", Json::from("手机")),
            ("mode", Json::from("wifi")),
            ("scope", Json::from("http://127.0.0.1:8767")),
            ("write", Json::Bool(false)),
            ("seen", Json::Int(1)),
            ("end", Json::Int(100)),
        ]);
        let (_, row) = Session::restore(&legacy).unwrap();
        assert_eq!(row.id, token);
        assert_eq!(row.device_id, token);
        assert!(row.receipt.is_none());
        assert!(!row.ledger);
        legacy.set("receipt", Json::Null);
        assert_eq!(Session::restore(&legacy).unwrap().1.scope, row.scope);
    }
    #[test]
    fn locked_device_retries_only_valid_sessions() {
        let mut mobile = Mobile::new([1; 32]);
        mobile.enabled = true;
        mobile.test_locked = true;
        let origin = "http://127.0.0.1:8767";
        let request = |mobile: &mut Mobile, secret: &str| {
            let raw = format!(
                "GET /v2/session HTTP/1.1\r\nHost: 127.0.0.1:8767\r\nCookie: nx_lan={secret}\r\n\r\n"
            );
            handle(
                mobile,
                &mut NoDesktop,
                &Request::read(&mut raw.as_bytes()).unwrap(),
                Direct {
                    mode: Mode::Wifi,
                    origin,
                    peer: "127.0.0.1",
                },
                2,
            )
            .code
        };
        let secret = token::<32>().unwrap();
        mobile.sessions.insert(
            sha256(secret.as_bytes()),
            Session {
                name: "test".into(),
                id: "one".into(),
                device_id: "one".into(),
                browser: String::new(),
                scope: origin.into(),
                mode: Mode::Wifi,
                relay: None,
                csrf: "csrf".into(),
                write: false,
                ledger: false,
                end: 100,
                seen: 1,
                saved_seen: 1,
                results: VecDeque::new(),
                channels: BTreeMap::new(),
                competing_control: Default::default(),
                competing_frames: Default::default(),
                receipt: None,
            },
        );
        assert_eq!(request(&mut mobile, &secret), 503);
        assert_eq!(request(&mut mobile, "invalid"), 403);
        let raw = format!(
            "GET /v2/status HTTP/1.1\r\nHost: 127.0.0.1:8767\r\nCookie: nx_lan={secret}\r\n\r\n"
        );
        let response = handle(
            &mut mobile,
            &mut NoDesktop,
            &Request::read(&mut raw.as_bytes()).unwrap(),
            Direct {
                mode: Mode::Wifi,
                origin,
                peer: "127.0.0.1",
            },
            2,
        );
        assert_eq!(response.code, 503);
        assert_eq!(
            Json::parse_bytes(&response.body).unwrap().str_at("reason"),
            Some("screen_locked")
        );
        mobile
            .sessions
            .get_mut(&sha256(secret.as_bytes()))
            .unwrap()
            .write = true;
        let body = r#"{"enabled":true}"#;
        let post = |mobile: &mut Mobile, cookie: &str, csrf: &str| {
            let raw = format!(
                "POST /v2/resume/toggle HTTP/1.1\r\nHost: 127.0.0.1:8767\r\nOrigin: {origin}\r\nCookie: nx_lan={cookie}\r\nX-NX-CSRF: {csrf}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            handle(
                mobile,
                &mut NoDesktop,
                &Request::read(&mut raw.as_bytes()).unwrap(),
                Direct {
                    mode: Mode::Wifi,
                    origin,
                    peer: "127.0.0.1",
                },
                2,
            )
        };
        assert_eq!(post(&mut mobile, "invalid", "csrf").code, 403);
        assert_eq!(post(&mut mobile, &secret, "wrong").code, 403);
        let response = post(&mut mobile, &secret, "csrf");
        assert_eq!(response.code, 503);
        assert_eq!(
            Json::parse_bytes(&response.body).unwrap().str_at("reason"),
            Some("screen_locked")
        );
        mobile
            .sessions
            .get_mut(&sha256(secret.as_bytes()))
            .unwrap()
            .write = false;
        mobile.test_locked = false;
        assert_eq!(request(&mut mobile, &secret), 200);
        let denied = dispatch(
            &mut mobile,
            &mut NoDesktop,
            Dispatch {
                mode: Mode::Wifi,
                origin,
                path: ledger::PATH,
                post: true,
                data: &object(),
                secret: Some(&secret),
                csrf: Some("csrf"),
                peer: "127.0.0.1",
                ua: "",
            },
            3,
        );
        assert_eq!(denied.code, 403);
        assert!(mobile.revoke("one"));
        assert_eq!(request(&mut mobile, &secret), 403);
    }
}
