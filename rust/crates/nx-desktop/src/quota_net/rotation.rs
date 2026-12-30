use super::*;

impl<'a, H: HttpPort + ?Sized, C: Clock + ?Sized> QuotaNet<'a, H, C> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn renew_credential(
        &self,
        path: &Path,
        before: &str,
        raw: &[u8],
        cancel: Option<&CancelFlag>,
        deadline_ms: u64,
        round: i64,
        recovering: bool,
    ) -> Result<(Json, String), Failure> {
        let failure = |code| Failure::code_str(code).with_phase(RENEWAL_PHASE);
        let store = &self.state.store;
        let document = credential_document(raw).map_err(|_| failure("credential_unreadable"))?;
        let identity = crate::account_switch::credential_identity(raw)
            .map_err(|_| failure("identity_mismatch"))?;
        let mut spent = self
            .state
            .shared
            .spent_grants
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _lock = nx_vault::exclusive_store_lock(store.snapshots_dir())
            .map_err(|_| failure("deferred"))?;
        if crate::account_switch::journal_requires_recovery(store).unwrap_or(true) {
            return Err(failure("deferred"));
        }
        if cancel.is_some_and(CancelFlag::is_cancelled) {
            return Err(failure("cancelled"));
        }
        // Use the same cross-process lock as the Codex auth store. This covers
        // the last read, server verification and replace of a live grant.
        let _auth_lock = if store.codex_home().is_dir() {
            let path = atomic::assert_safe_path(&store.codex_home().join("auth.lock"))
                .map_err(|_| failure("credential_unreadable"))?;
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .map_err(|_| failure("deferred"))?;
            lock.try_lock().map_err(|_| failure("deferred"))?;
            Some(lock)
        } else {
            None
        };
        let previous =
            fs::read(atomic::assert_safe_path(path).map_err(|_| failure("credential_unreadable"))?)
                .map_err(|_| failure("credential_unreadable"))?;
        let fingerprint = nx_vault::sha256::digest_hex(&previous);
        if fingerprint != before {
            if crate::account_switch::credential_identity(&previous).as_ref() != Ok(&identity) {
                return Err(failure("identity_mismatch"));
            }
            let decoded = nx_vault::credential::decode_credential_bytes(&previous)
                .map_err(|_| failure("credential_unreadable"))?;
            let current =
                credential_document(&decoded).map_err(|_| failure("credential_unreadable"))?;
            if current.access_token == document.access_token {
                return Err(failure("deferred"));
            }
            let policy_fingerprint =
                credential_fingerprint(&decoded).map_err(|_| failure("credential_unreadable"))?;
            let quota = self
                .primary_work(
                    &document.email,
                    path,
                    &fingerprint,
                    &current.access_token,
                    &document.account_id,
                    cancel,
                    deadline_ms,
                    round,
                )
                .map_err(|failure| {
                    if failure.code.as_str() == Some("reauth_required") {
                        failure.with_phase(RENEWAL_PHASE)
                    } else {
                        failure
                    }
                });
            return match quota {
                Ok(value) => Ok((value, fingerprint)),
                Err(failure) => {
                    if store.raw_fingerprint(path).as_deref() == Some(fingerprint.as_str()) {
                        Err(failure.with_delivery_fingerprints(&fingerprint, &policy_fingerprint))
                    } else {
                        Err(failure)
                    }
                }
            };
        }
        let pending_file = pending_path(store, &document.email);
        let mut pending = PendingRotation::load(&pending_file)?;
        let live = path == store.auth_path();
        let mut current = RotationCopy {
            path,
            previous,
            document: document.document,
            fingerprint,
            live,
        };
        if let Some(record) = &pending {
            spent.insert(record.old_grant_sha256.clone());
            let age = self.clock.now_unix().saturating_sub(record.created_at);
            if !(0..ROTATION_TTL_SECONDS).contains(&age)
                || record.account_id != document.account_id
                || record.workspace != document.workspace
                || !record.copy(live).is_some_and(|slot| slot.matches(before))
            {
                // An unchanged sibling never authorizes overwriting a new login.
                PendingRotation::remove(&pending_file)?;
                pending = None;
            }
        }
        let verify = |fp: &str, access: &str| {
            self.primary_work(
                &document.email,
                path,
                fp,
                access,
                &document.account_id,
                cancel,
                deadline_ms,
                round,
            )
        };
        // A stale routing hint skipped the ordinary request. Probe the current
        // login and let its own 401 enter the normal exchange path.
        if recovering && pending.is_none() {
            match verify(before, &document.access_token) {
                Err(error) if error.details.int_at("http_status") == Some(401) => {}
                result => return result.map(|value| (value, before.to_owned())),
            }
        }

        let snapshot = store
            .snapshot_path(&document.email)
            .map_err(|_| failure("credential_unreadable"))?;
        let sibling = if live {
            snapshot.as_path()
        } else {
            store.auth_path()
        };
        let sibling_path =
            atomic::assert_safe_path(sibling).map_err(|_| failure("credential_unreadable"))?;
        let tracked = pending.as_ref().and_then(|r| r.copy(!live));
        let mut mirror = match fs::read(sibling_path) {
            Ok(bytes) => {
                let fp = nx_vault::sha256::digest_hex(&bytes);
                let same_identity =
                    crate::account_switch::credential_identity(&bytes).as_ref() == Ok(&identity);
                let parsed = credential_document(&bytes).ok();
                let token = parsed.as_ref().and_then(|doc| refresh_token(&doc.document));
                if let Some(slot) = tracked {
                    if slot.matches(&fp) {
                        if !same_identity || parsed.is_none() {
                            return Err(failure("credential_unreadable"));
                        }
                    } else {
                        // A missing/unreadable copy, or the same spent grant
                        // rewritten with different metadata, isn't a commit.
                        if parsed.is_none()
                            || (same_identity
                                && token.is_none_or(|t| {
                                    let hash = nx_vault::sha256::digest_hex(t.as_bytes());
                                    unspent_marker(store, &spent, &hash).is_err()
                                }))
                        {
                            return Err(failure("credential_unreadable"));
                        }
                    }
                }
                if same_identity && token.is_some() {
                    Some(RotationCopy {
                        path: sibling,
                        previous: bytes,
                        fingerprint: fp,
                        live: !live,
                        document: parsed
                            .ok_or_else(|| failure("credential_unreadable"))?
                            .document,
                    })
                } else {
                    None
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && tracked.is_none() => None,
            Err(_) => return Err(failure("credential_unreadable")),
        };

        // A separately written sibling must not receive the pending bytes.
        // It may still share the grant about to be exchanged (e.g. a freshly
        // encrypted snapshot of the already published live credential).
        let independent =
            mirror.take_if(|copy| tracked.is_none_or(|slot| !slot.matches(&copy.fingerprint)));
        let mut source = current.document.clone();
        if let Some(record) = &mut pending {
            let bytes = record.credential.as_bytes();
            let candidate = credential_document(bytes).ok();
            let grant = candidate
                .as_ref()
                .and_then(|doc| refresh_token(&doc.document))
                .map(|token| nx_vault::sha256::digest_hex(token.as_bytes()));
            if record.version != 2
                || record.email != document.email
                || crate::account_switch::credential_identity(bytes).as_ref() != Ok(&identity)
                || grant.as_ref().is_none_or(|g| g == &record.old_grant_sha256)
            {
                PendingRotation::remove(&pending_file)?;
                return Err(failure("identity_mismatch"));
            }
            let candidate = candidate.ok_or_else(|| failure("identity_mismatch"))?;
            // If the process died between the POST and sealing its result,
            // even a still-valid access token must not republish a spent grant.
            let grant = grant.ok_or_else(|| failure("identity_mismatch"))?;
            if let Err(error) = unspent_marker(store, &spent, &grant) {
                if error.code.as_str() == Some("reauth_required") {
                    PendingRotation::remove(&pending_file)?;
                }
                return Err(error);
            }
            source = candidate.document;
            let needs_access = record.needs_access;
            if record.is_published(&current)
                || mirror
                    .as_ref()
                    .is_some_and(|copy| record.is_published(copy))
            {
                // Verification already succeeded before the first replace.
                // Finish both copies before a 401 can consume the next grant.
                record.commit(&pending_file, &source, &mut current, mirror.as_mut())?;
                pending = None;
            }
            if !needs_access {
                match verify(&current.fingerprint, &candidate.access_token) {
                    Ok(value) => {
                        if let Some(record) = &mut pending {
                            record.commit(&pending_file, &source, &mut current, mirror.as_mut())?;
                        }
                        return Ok((value, current.fingerprint));
                    }
                    Err(error) if error.details.int_at("http_status") == Some(401) => {}
                    Err(error) => {
                        if error.code.as_str() == Some("identity_mismatch") {
                            PendingRotation::remove(&pending_file)?;
                        }
                        return Err(renewal_failure(error));
                    }
                }
            }
        }

        if let Some(copy) = independent {
            if refresh_token(&copy.document) == refresh_token(&source) {
                mirror = Some(copy);
            }
        }
        let (updated, rotated, needs_access) =
            self.exchange_grant(&source, &mut spent, deadline_ms)?;
        let plain = updated.to_compact().map_err(|_| failure("schema"))?;
        if crate::account_switch::credential_identity(plain.as_bytes()).as_ref() != Ok(&identity)
            || credential_document(plain.as_bytes()).is_err()
        {
            return Err(failure("identity_mismatch"));
        }
        if rotated || pending.is_some() {
            let baseline = |is_live| {
                if live == is_live {
                    Some(current.baseline())
                } else {
                    mirror.as_ref().map(RotationCopy::baseline)
                }
            };
            let record = PendingRotation {
                version: 2,
                email: document.email.clone(),
                account_id: document.account_id.clone(),
                workspace: document.workspace.clone(),
                old_grant_sha256: nx_vault::sha256::digest_hex(
                    refresh_token(&current.document)
                        .ok_or_else(|| failure("reauth_required"))?
                        .as_bytes(),
                ),
                live: baseline(true),
                snapshot: baseline(false),
                credential: plain,
                created_at: self.clock.now_unix(),
                needs_access,
            };
            record.save_exchange(&pending_file)?;
            pending = Some(record);
        }
        if needs_access {
            return Err(failure("schema"));
        }
        let access = updated
            .get_path(&["tokens", "access_token"])
            .and_then(Json::as_str)
            .ok_or_else(|| failure("schema"))?;
        let quota = verify(&current.fingerprint, access).map_err(renewal_failure);
        if let Some(record) = &mut pending {
            match &quota {
                Ok(_) => record.commit(&pending_file, &updated, &mut current, mirror.as_mut())?,
                Err(error) if error.code.as_str() == Some("identity_mismatch") => {
                    PendingRotation::remove(&pending_file)?;
                }
                Err(_) => {}
            }
        } else if quota.is_ok() {
            current.publish(&updated, None)?;
            if let Some(mirror) = &mut mirror {
                mirror.publish(&updated, None)?;
            }
        }
        quota.map(|value| (value, current.fingerprint))
    }

    fn exchange_grant(
        &self,
        document: &Json,
        spent: &mut HashSet<String>,
        deadline_ms: u64,
    ) -> Result<(Json, bool, bool), Failure> {
        let failure = renewal_error;
        let token = refresh_token(document).ok_or_else(|| failure("reauth_required"))?;
        let grant = nx_vault::sha256::digest_hex(token.as_bytes());
        let marker = unspent_marker(&self.state.store, spent, &grant)?;
        let mut updated = document.clone();
        let tokens = updated.get_mut("tokens").ok_or_else(|| failure("schema"))?;
        let client_id = match tokens.get("oauth_provenance") {
            None | Some(Json::Null) => OAUTH_CLIENT_ID,
            Some(provenance)
                if provenance
                    .str_at("issuer")
                    .is_some_and(|issuer| issuer.trim_end_matches('/') == OAUTH_ISSUER) =>
            {
                provenance
                    .str_at("client_id")
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| failure("schema"))?
            }
            Some(_) => return Err(failure("schema")),
        };
        let body = Json::object([
            ("client_id", client_id.into()),
            ("grant_type", "refresh_token".into()),
            ("refresh_token", token.into()),
        ])
        .to_bytes()
        .map_err(|_| failure("schema"))?;
        let request = HttpRequest {
            method: "POST".to_owned(),
            url: OAUTH_REFRESH_URL.to_owned(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body,
        };

        // The store lock serializes claims. Never POST without a durable
        // marker independent of the replaceable pending credential. A crash
        // or an unreadable success leaves it in place. Explicit transport
        // failures follow the existing unanswered-grant retry policy.
        check_deadline(self.clock, deadline_ms).map_err(renewal_failure)?;
        nx_vault::credential::write_credential_bytes(&marker, b"{}", None)
            .map_err(|_| failure("credential_unreadable"))?;
        let response = match self.send_request(&request, RENEWAL_PHASE, deadline_ms) {
            Ok(response) => response,
            Err(error) => {
                PendingRotation::remove(&marker)?;
                return Err(error);
            }
        };
        if response.status == 400 && response.body.len() <= 16 * 1024 {
            let rejected = Json::parse_bytes(&response.body).ok().is_some_and(|body| {
                let code = body
                    .str_at("error")
                    .or_else(|| body.get("error")?.str_at("code"));
                matches!(
                    code,
                    Some(
                        "invalid_grant"
                            | "refresh_token_expired"
                            | "refresh_token_reused"
                            | "refresh_token_invalidated"
                    )
                )
            });
            if rejected {
                spent.insert(grant.clone());
                return Err(failure("reauth_required"));
            }
        }
        if !(200..300).contains(&response.status) {
            PendingRotation::remove(&marker)?;
        }
        let issued = decode_json_response(response, RENEWAL_PHASE, self.clock.now_unix())
            .map_err(renewal_failure)?;
        let rotated_grant = issued
            .str_at("refresh_token")
            .is_some_and(|next| next != token && !next.trim().is_empty());
        if rotated_grant {
            spent.insert(grant);
        } else {
            PendingRotation::remove(&marker)?;
        }
        let access = issued
            .str_at("access_token")
            .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic()));
        // Keep the old access only as a placeholder for local identity checks.
        // A missing access must force a new exchange with the rotated grant.
        if let Some(access) = access {
            tokens.set("access_token", access.into());
        }
        for key in ["id_token", "refresh_token"] {
            if let Some(value) = issued.str_at(key).filter(|value| !value.trim().is_empty()) {
                tokens.set(key, value.into());
            }
        }
        let now = self.clock.now_unix();
        let seconds = now.rem_euclid(86_400);
        updated.set(
            "last_refresh",
            format!(
                "{}T{:02}:{:02}:{:02}Z",
                crate::service::utc_day(now),
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60,
            )
            .into(),
        );
        Ok((updated, rotated_grant, access.is_none()))
    }
}
fn renewal_error(code: &str) -> Failure {
    Failure::code_str(code).with_phase(RENEWAL_PHASE)
}

fn renewal_failure(mut failure: Failure) -> Failure {
    if matches!(failure.code, Json::Int(401 | 403)) {
        failure.code = "reauth_required".into();
    }
    failure.with_phase(RENEWAL_PHASE)
}

const ROTATION_TTL_SECONDS: i64 = 24 * 60 * 60;

fn unspent_marker(store: &Store, spent: &HashSet<String>, grant: &str) -> Result<PathBuf, Failure> {
    let marker = atomic::assert_safe_path(
        &store
            .data_dir()
            .join("renewals")
            .join(format!("{grant}.spent")),
    )
    .map_err(|_| renewal_error("credential_unreadable"))?;
    if spent.contains(grant)
        || marker
            .try_exists()
            .map_err(|_| renewal_error("credential_unreadable"))?
    {
        return Err(renewal_error("reauth_required"));
    }
    Ok(marker)
}

// The snapshot slot is keyed by email. A workspace change must find and
// retire the previous record, even when the other copy is still unchanged.
fn pending_path(store: &Store, email: &str) -> PathBuf {
    let key = nx_vault::sha256::digest_hex(email.to_ascii_lowercase().as_bytes());
    store
        .data_dir()
        .join("renewals")
        .join(format!("{key}.json"))
}

// Only a hint for routing. Authenticate records under both locks.
pub(super) fn pending_exists(store: &Store, email: &str) -> bool {
    let path = pending_path(store, email);
    [path.with_extension("next"), path]
        .iter()
        .any(|p| atomic::assert_safe_path(p).is_ok_and(|p| p.is_file()))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PendingCopy {
    baseline: String,
    // Exact bytes planned before replace, including the randomized DPAPI envelope.
    // A match on disk is the commit receipt, even if we crashed just after replace.
    target: Option<String>,
}

impl PendingCopy {
    fn matches(&self, fp: &str) -> bool {
        self.baseline == fp || self.target.as_deref() == Some(fp)
    }
}

struct RotationCopy<'a> {
    path: &'a Path,
    previous: Vec<u8>,
    document: Json,
    fingerprint: String,
    live: bool,
}

impl RotationCopy<'_> {
    fn baseline(&self) -> PendingCopy {
        PendingCopy {
            baseline: self.fingerprint.clone(),
            target: None,
        }
    }

    fn publish(
        &mut self,
        source: &Json,
        journal: Option<(&mut PendingRotation, &Path)>,
    ) -> Result<(), Failure> {
        if journal
            .as_ref()
            .is_some_and(|(record, _)| record.is_published(self))
        {
            return Ok(());
        }
        let mut updated = self.document.clone();
        let plain = copy_rotation(source, &mut updated)?;
        let replacement = if self.live {
            plain
        } else {
            nx_vault::credential::encode_credential_bytes(&plain)
                .map_err(|_| renewal_error("credential_unreadable"))?
        };
        let target = nx_vault::sha256::digest_hex(&replacement);
        if let Some((record, path)) = journal {
            let slot = if self.live {
                &mut record.live
            } else {
                &mut record.snapshot
            };
            let slot = slot
                .as_mut()
                .ok_or_else(|| renewal_error("identity_mismatch"))?;
            if slot.baseline != self.fingerprint {
                return Err(renewal_error("identity_mismatch"));
            }
            slot.target = Some(target.clone());
            record.save(path)?;
        }
        crate::account_switch::publish_credential_rotation(self.path, &self.previous, &replacement)
            .map_err(|_| renewal_error("credential_unreadable"))?;
        self.previous = replacement;
        self.fingerprint = target;
        self.document = updated;
        Ok(())
    }

    fn confirm(&self) -> Result<(), Failure> {
        if nx_vault::credential::fingerprint(self.path).as_ref() != Some(&self.fingerprint) {
            return Err(renewal_error("credential_unreadable"));
        }
        Ok(())
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PendingRotation {
    version: u8,
    email: String,
    account_id: String,
    workspace: String,
    old_grant_sha256: String,
    live: Option<PendingCopy>,
    snapshot: Option<PendingCopy>,
    credential: String,
    created_at: i64,
    needs_access: bool,
}

impl PendingRotation {
    fn read(path: &Path) -> Result<Option<Self>, Failure> {
        let unreadable = |_| renewal_error("credential_unreadable");
        let path = atomic::assert_safe_path(path).map_err(unreadable)?;
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(renewal_error("credential_unreadable")),
        };
        // Normal auth.json also accepts plaintext. A pending grant never does.
        if !Json::parse_bytes(&bytes)
            .is_ok_and(|v| v.get(nx_vault::credential::FORMAT_KEY).is_some())
        {
            return Err(renewal_error("credential_unreadable"));
        }
        let plain = nx_vault::credential::decode_credential_bytes(&bytes).map_err(unreadable)?;
        serde_json::from_slice(&plain)
            .map(Some)
            .map_err(|_| renewal_error("credential_unreadable"))
    }

    fn save(&self, path: &Path) -> Result<(), Failure> {
        let bytes = serde_json::to_vec(self).map_err(|_| renewal_error("schema"))?;
        nx_vault::credential::write_credential_bytes(path, &bytes, None)
            .map_err(|_| renewal_error("credential_unreadable"))
    }

    fn remove(path: &Path) -> Result<(), Failure> {
        let path =
            atomic::assert_safe_path(path).map_err(|_| renewal_error("credential_unreadable"))?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(renewal_error("credential_unreadable")),
        }
    }

    fn copy(&self, live: bool) -> Option<&PendingCopy> {
        if live {
            self.live.as_ref()
        } else {
            self.snapshot.as_ref()
        }
    }

    fn is_published(&self, copy: &RotationCopy<'_>) -> bool {
        self.copy(copy.live).and_then(|slot| slot.target.as_ref()) == Some(&copy.fingerprint)
    }

    fn load(path: &Path) -> Result<Option<Self>, Failure> {
        // Replacement can be denied by an open handle. The newer, separately
        // sealed response always takes precedence over the consumed predecessor.
        let next = path.with_extension("next");
        if let Some(record) = Self::read(&next)? {
            record.save(path)?;
            Self::remove(&next)?;
            return Ok(Some(record));
        }
        Self::read(path)
    }

    fn save_exchange(&self, path: &Path) -> Result<(), Failure> {
        if let Err(error) = self.save(path) {
            self.save(&path.with_extension("next"))?;
            return Err(error);
        }
        Ok(())
    }

    fn commit(
        &mut self,
        path: &Path,
        source: &Json,
        current: &mut RotationCopy<'_>,
        mirror: Option<&mut RotationCopy<'_>>,
    ) -> Result<(), Failure> {
        current.publish(source, Some((self, path)))?;
        if let Some(mirror) = mirror {
            mirror.publish(source, Some((self, path)))?;
            mirror.confirm()?;
        }
        current.confirm()?;
        Self::remove(path)
    }
}

fn copy_rotation(source: &Json, target: &mut Json) -> Result<Vec<u8>, Failure> {
    let tokens = target
        .get_mut("tokens")
        .ok_or_else(|| renewal_error("schema"))?;
    for key in ["access_token", "id_token", "refresh_token"] {
        if let Some(value) = source.get_path(&["tokens", key]) {
            tokens.set(key, value.clone());
        }
    }
    if let Some(refresh) = source.get("last_refresh") {
        target.set("last_refresh", refresh.clone());
    }
    target.to_bytes().map_err(|_| renewal_error("schema"))
}

#[cfg(all(test, windows))]
mod preflight_tests {
    use super::*;
    use crate::ports::{FakeClock, FakeHttp};

    const EMAIL: &str = "rotation@example.invalid";
    const ISSUED: &str = r#"{"access_token":"new-access","refresh_token":"new-refresh"}"#;
    const FINAL: &str = r#"{"access_token":"final-access","refresh_token":"final-refresh"}"#;
    const USAGE: &str = r#"{"email":"rotation@example.invalid","account_id":"fixture","plan_type":"plus","rate_limit":{"primary_window":{"used_percent":25,"limit_window_seconds":18000,"reset_at":1700018000},"secondary_window":null}}"#;

    struct Rotation {
        root: PathBuf,
        state: QuotaState,
        clock: FakeClock,
        http: FakeHttp,
        pending: PathBuf,
        original: Vec<u8>,
    }

    impl Drop for Rotation {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    impl Rotation {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("nx-rotation-{}", nx_vault::random_hex(8)));
            let store = Store::new(root.join("store"), root.join("codex")).unwrap();
            store.ensure_layout().unwrap();
            let claims = nx_vault::base64::encode_url_nopad(
                format!(r#"{{"email":"{EMAIL}","sub":"one"}}"#).as_bytes(),
            );
            let original = format!(r#"{{"tokens":{{"account_id":"fixture","access_token":"old-access","refresh_token":"old-refresh","id_token":"e30.{claims}.fixture"}}}}"#).into_bytes();
            store.write_snapshot(EMAIL, &original).unwrap();
            store.write_live_raw(&original).unwrap();
            Self {
                pending: pending_path(&store, EMAIL),
                state: QuotaState::new(store),
                root,
                original,
                clock: FakeClock::new(1_700_000_000),
                http: FakeHttp::new(),
            }
        }

        fn push(&self, status: u16, body: &str) {
            self.http.push_response(HttpResponse {
                status,
                headers: vec![],
                body: body.as_bytes().to_vec(),
            });
        }

        fn query(&self) -> Json {
            self.query_copy(true)
        }

        fn query_copy(&self, live: bool) -> Json {
            QuotaNet::new(&self.http, &self.clock, &self.state).query(
                EMAIL,
                live,
                QueryMode::Preflight,
                None,
            )
        }

        fn restart(&mut self) {
            self.state.shared.spent_grants.lock().unwrap().clear();
            self.state = QuotaState::new(self.state.store.clone());
            self.clock.advance(120);
        }

        fn assert_posts(&self, expected: &[&str]) {
            let requests = self.http.requests();
            let mut posts = requests.iter().filter(|r| r.method == "POST");
            for expected in expected {
                let post = posts.next().expect("missing exchange");
                assert!(
                    Json::parse_bytes(&post.body)
                        .unwrap()
                        .str_at("refresh_token")
                        == Some(*expected)
                );
            }
            assert!(posts.next().is_none(), "unexpected grant replay");
        }

        fn assert_committed(&self, expected: &str) {
            for path in [
                self.state.store.auth_path().to_owned(),
                self.state.store.snapshot_path(EMAIL).unwrap(),
            ] {
                let doc = credential_document(&fs::read(path).unwrap()).unwrap();
                assert!(refresh_token(&doc.document) == Some(expected));
            }
            assert!(!pending_exists(&self.state.store, EMAIL));
        }

        fn rotate(&self, status: u16, body: &str) -> Json {
            self.push(401, "{}");
            self.push(200, ISSUED);
            self.push(status, body);
            self.query()
        }

        fn assert_pending(&self) {
            assert!(self.state.store.read_live_raw().unwrap() == self.original);
            let encrypted = fs::read(&self.pending).unwrap();
            assert!(!String::from_utf8_lossy(&encrypted).contains("new-refresh"));
            let pending = PendingRotation::read(&self.pending).ok().flatten().unwrap();
            assert!(pending.credential.contains("new-refresh"));
            assert!(self.spent());
        }

        fn spent(&self) -> bool {
            self.state
                .shared
                .spent_grants
                .lock()
                .unwrap()
                .contains(&nx_vault::sha256::digest_hex(b"old-refresh"))
        }

        fn recover(&self) {
            self.clock.advance(120);
            self.push(200, USAGE);
            assert_eq!(self.query().bool_at("ok"), Some(true));
            let requests = self.http.requests();
            assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
            assert!(requests
                .last()
                .unwrap()
                .headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "Bearer new-access"));
            for path in [
                self.state.store.auth_path().to_owned(),
                self.state.store.snapshot_path(EMAIL).unwrap(),
            ] {
                let doc = credential_document(&fs::read(path).unwrap()).unwrap();
                assert!(refresh_token(&doc.document) == Some("new-refresh"));
                assert!(doc.access_token == "new-access");
            }
            assert!(!self.pending.exists());
            assert!(self.spent());
        }
    }

    #[test]
    fn rotated_grant_then_transient_429_recovers_in_same_process() {
        let f = Rotation::new();
        let result = f.rotate(429, "{}");
        assert_eq!(result.int_at("error_code"), Some(429));
        assert_eq!(result.bool_at("paused"), Some(false));
        f.assert_pending();
        assert_eq!(f.query().bool_at("policy_shortcut"), Some(true));
        f.recover();
    }

    #[test]
    fn rotated_grant_then_transient_error_recovers_after_restart() {
        for expected in [
            Json::Int(503),
            "schema".into(),
            "timeout".into(),
            "network".into(),
        ] {
            let mut f = Rotation::new();
            f.push(401, "{}");
            f.push(200, ISSUED);
            match expected.as_str() {
                Some("timeout") => f.http.push_error(PortError::Timeout),
                Some("network") => f.http.push_error(PortError::Unavailable),
                Some("schema") => f.push(200, "{}"),
                _ => f.push(503, "{}"),
            }
            let result = f.query();
            assert_eq!(result.get("error_code"), Some(&expected));
            assert_eq!(result.bool_at("paused"), Some(false));
            f.assert_pending();
            f.state.shared.spent_grants.lock().unwrap().clear();
            f.state = QuotaState::new(f.state.store.clone());
            assert!(!f.spent());
            if expected.as_str() == Some("schema") {
                policy_failed(
                    &f.state,
                    f.clock.now_unix() as f64,
                    EMAIL,
                    &credential_fingerprint(&f.original).unwrap(),
                    &"reauth_required".into(),
                    &Json::object([("phase", RENEWAL_PHASE.into())]),
                    "account",
                )
                .unwrap();
            }
            f.recover();
        }
    }

    #[test]
    fn rotated_grant_identity_mismatch_drops_pending_and_blocks() {
        for bad in [
            USAGE.replace("fixture", "other"),
            USAGE.replace(EMAIL, "other@example.invalid"),
        ] {
            let f = Rotation::new();
            f.rotate(503, "{}");
            f.assert_pending();
            f.clock.advance(120);
            f.push(200, &bad);
            let rejected = f.query();
            assert_eq!(rejected.str_at("error_code"), Some("identity_mismatch"));
            assert_eq!(rejected.bool_at("paused"), Some(true));
            assert!(!f.pending.exists());
            assert!(f.state.store.read_live_raw().unwrap() == f.original);
            assert_eq!(f.query().str_at("error_code"), Some("reauth_required"));
            assert_eq!(f.http.requests().len(), 4);
        }
    }

    #[test]
    fn rotated_grant_then_publish_conflict_keeps_pending() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = Rotation::new();
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(f.state.store.auth_path())
            .unwrap();
        let failed = f.rotate(200, USAGE);
        assert_eq!(failed.str_at("error_code"), Some("credential_unreadable"));
        assert_eq!(failed.bool_at("paused"), Some(false));
        f.assert_pending();
        drop(guard);
        f.recover();
    }

    #[test]
    fn oauth_endpoint_429_and_no_rotation_failure_retry_the_unspent_grant() {
        for rotated in [false, true] {
            let f = Rotation::new();
            f.push(401, "{}");
            if rotated {
                f.push(429, "{}");
            } else {
                f.push(200, r#"{"access_token":"first"}"#);
                f.push(503, "{}");
            }
            let result = f.query();
            assert_eq!(
                result.int_at("error_code"),
                Some(if rotated { 429 } else { 503 })
            );
            assert_eq!(result.bool_at("paused"), Some(false));
            assert!(!f.pending.exists() && !f.spent());
            f.clock.advance(120);
            assert_eq!(f.rotate(200, USAGE).bool_at("ok"), Some(true));
            assert_eq!(
                f.http
                    .requests()
                    .iter()
                    .filter(|r| r.method == "POST")
                    .count(),
                2
            );
        }
    }

    #[test]
    fn mirror_conflict_recovers_without_replacing_committed_live_again() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = Rotation::new();
        let path = f.state.store.snapshot_path(EMAIL).unwrap();
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&path)
            .unwrap();
        assert_eq!(
            f.rotate(200, USAGE).str_at("error_code"),
            Some("credential_unreadable")
        );
        assert!(f.pending.exists());
        drop(guard);
        let live = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(f.state.store.auth_path())
            .unwrap();
        f.recover();
        drop(live);
    }

    #[test]
    fn pending_does_not_overwrite_a_new_login_or_cross_workspaces() {
        for workspace in ["fixture", "other"] {
            let f = Rotation::new();
            f.rotate(503, "{}");
            f.assert_pending();
            let newer = String::from_utf8(f.original.clone())
                .unwrap()
                .replace("fixture", workspace)
                .replace("old-access", "other-access")
                .replace("old-refresh", "other-refresh");
            f.state.store.write_live_raw(newer.as_bytes()).unwrap();
            f.state
                .store
                .write_snapshot(EMAIL, newer.as_bytes())
                .unwrap();
            f.push(200, &USAGE.replace("fixture", workspace));
            assert_eq!(f.query().bool_at("ok"), Some(true));
            assert!(f.state.store.read_live_raw().unwrap() == newer.as_bytes());
            assert!(f
                .http
                .requests()
                .last()
                .unwrap()
                .headers
                .iter()
                .any(|(_, v)| v == "Bearer other-access"));
            assert!(!f.pending.exists());
        }
    }

    #[test]
    fn pending_replace_denied_after_second_exchange_recovers_without_replay() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut f = Rotation::new();
        f.rotate(503, "{}");
        f.assert_pending();
        f.clock.advance(120);
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&f.pending)
            .unwrap();
        f.push(401, "{}");
        f.push(200, FINAL);
        assert_eq!(
            f.query().str_at("error_code"),
            Some("credential_unreadable")
        );
        f.assert_posts(&["old-refresh", "new-refresh"]);
        let next = fs::read(f.pending.with_extension("next")).unwrap();
        assert!(!String::from_utf8_lossy(&next).contains("final-refresh"));
        drop(guard);
        f.restart();
        f.push(200, USAGE);
        assert_eq!(f.query().bool_at("ok"), Some(true));
        f.assert_posts(&["old-refresh", "new-refresh"]);
        f.assert_committed("final-refresh");
    }

    #[test]
    fn both_pending_writes_denied_leave_a_durable_claim_before_post() {
        use std::os::windows::fs::OpenOptionsExt;

        struct BlockRecovery<'a>(&'a Rotation);
        impl HttpPort for BlockRecovery<'_> {
            fn send(&self, request: &HttpRequest) -> Result<HttpResponse, PortError> {
                if request.method == "POST" {
                    let digest = nx_vault::sha256::digest_hex(b"new-refresh");
                    let marker = self.0.pending.with_file_name(format!("{digest}.spent"));
                    assert!(nx_vault::credential::read_credential_bytes(&marker).is_ok());
                    // The fallback was absent when the journal was loaded.
                    fs::create_dir(self.0.pending.with_extension("next")).unwrap();
                }
                self.0.http.send(request)
            }
        }

        let mut f = Rotation::new();
        f.rotate(503, "{}");
        f.assert_pending();
        f.clock.advance(120);
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&f.pending)
            .unwrap();
        f.push(401, "{}");
        f.push(200, FINAL);
        let failed = QuotaNet::new(&BlockRecovery(&f), &f.clock, &f.state).query(
            EMAIL,
            true,
            QueryMode::Preflight,
            None,
        );
        assert_eq!(failed.str_at("error_code"), Some("credential_unreadable"));
        drop(guard);
        fs::remove_dir(f.pending.with_extension("next")).unwrap();
        f.restart();
        assert_eq!(f.query().str_at("error_code"), Some("reauth_required"));
        f.assert_posts(&["old-refresh", "new-refresh"]);
        assert!(!f.pending.exists());
        assert!(f.state.store.read_live_raw().unwrap() == f.original);
    }

    #[test]
    fn unreadable_success_is_not_replayed_after_restart() {
        for second in [false, true] {
            let mut f = Rotation::new();
            if second {
                f.rotate(503, "{}");
                f.assert_pending();
                f.clock.advance(120);
            }
            f.push(401, "{}");
            f.push(200, "{");
            assert_eq!(f.query().str_at("error_code"), Some("schema"));
            f.restart();
            f.push(if second { 200 } else { 401 }, USAGE);
            assert_eq!(f.query().str_at("error_code"), Some("reauth_required"));
            if second {
                f.assert_posts(&["old-refresh", "new-refresh"]);
            } else {
                f.assert_posts(&["old-refresh"]);
            }
            assert!(f.state.store.read_live_raw().unwrap() == f.original);
            assert!(!f.pending.exists());
        }
    }

    #[test]
    fn partial_commit_repairs_either_copy_before_refreshing_on_401() {
        use std::os::windows::fs::OpenOptionsExt;
        for first_live in [true, false] {
            for query_live in [true, false] {
                let mut f = Rotation::new();
                let blocked = if first_live {
                    f.state.store.snapshot_path(EMAIL).unwrap()
                } else {
                    f.state.store.auth_path().to_owned()
                };
                let guard = OpenOptions::new()
                    .read(true)
                    .share_mode(3)
                    .open(&blocked)
                    .unwrap();
                f.push(401, "{}");
                f.push(200, ISSUED);
                f.push(200, USAGE);
                assert_eq!(
                    f.query_copy(first_live).str_at("error_code"),
                    Some("credential_unreadable")
                );
                let record = PendingRotation::read(&f.pending).ok().flatten().unwrap();
                for (live, fp) in [
                    (
                        true,
                        f.state.store.raw_fingerprint(f.state.store.auth_path()),
                    ),
                    (false, f.state.store.snapshot_raw_fingerprint(EMAIL)),
                ] {
                    let slot = record.copy(live).unwrap();
                    assert_eq!(slot.target.as_ref() == fp.as_ref(), live == first_live);
                    assert_eq!(Some(&slot.baseline) == fp.as_ref(), live != first_live);
                }
                f.restart();
                assert_eq!(
                    f.query_copy(query_live).str_at("error_code"),
                    Some("credential_unreadable")
                );
                assert!(f.pending.is_file());
                assert_eq!(f.http.requests().len(), 3);
                drop(guard);
                f.restart();
                f.push(401, "{}");
                f.push(200, FINAL);
                f.push(200, USAGE);
                assert_eq!(f.query_copy(query_live).bool_at("ok"), Some(true));
                f.assert_posts(&["old-refresh", "new-refresh"]);
                f.assert_committed("final-refresh");
            }
        }
    }

    #[test]
    fn rewrapped_snapshot_sharing_the_next_grant_joins_the_next_rotation() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut f = Rotation::new();
        let snapshot = f.state.store.snapshot_path(EMAIL).unwrap();
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(&snapshot)
            .unwrap();
        assert_eq!(
            f.rotate(200, USAGE).str_at("error_code"),
            Some("credential_unreadable")
        );
        drop(guard);
        let published = f.state.store.read_live_raw().unwrap();
        f.state.store.write_snapshot(EMAIL, &published).unwrap();
        f.restart();
        f.push(401, "{}");
        f.push(200, FINAL);
        f.push(200, USAGE);
        assert_eq!(f.query().bool_at("ok"), Some(true));
        f.assert_posts(&["old-refresh", "new-refresh"]);
        f.assert_committed("final-refresh");
    }

    #[test]
    fn external_live_login_retires_pending_despite_unchanged_snapshot_and_refreshes() {
        for workspace in ["fixture", "other"] {
            let mut f = Rotation::new();
            f.rotate(503, "{}");
            f.assert_pending();
            let snapshot = f.state.store.snapshot_path(EMAIL).unwrap();
            let untouched = fs::read(&snapshot).unwrap();
            let login = String::from_utf8(f.original.clone())
                .unwrap()
                .replace("fixture", workspace)
                .replace("old-access", "external-access")
                .replace("old-refresh", "external-refresh");
            f.state.store.write_live_raw(login.as_bytes()).unwrap();
            f.restart();
            f.push(401, "{}");
            f.push(200, FINAL);
            f.push(200, &USAGE.replace("fixture", workspace));
            assert_eq!(f.query().bool_at("ok"), Some(true));
            f.assert_posts(&["old-refresh", "external-refresh"]);
            assert!(fs::read(&snapshot).unwrap() == untouched);
            assert!(!f.pending.exists());
            let doc = credential_document(&f.state.store.read_live_raw().unwrap()).unwrap();
            assert!(refresh_token(&doc.document) == Some("final-refresh"));
        }
    }

    #[test]
    fn expired_pending_never_restores_tokens_over_identical_old_bytes() {
        for age in [ROTATION_TTL_SECONDS, 365 * 86400] {
            let mut f = Rotation::new();
            f.rotate(503, "{}");
            f.assert_pending();
            f.restart();
            f.clock.advance(age - 120);
            f.state.store.write_live_raw(&f.original).unwrap();
            f.push(200, USAGE);
            assert_eq!(f.query().bool_at("ok"), Some(true));
            assert!(!f.pending.exists());
            assert!(f.state.store.read_live_raw().unwrap() == f.original);
            assert!(f
                .http
                .requests()
                .last()
                .unwrap()
                .headers
                .iter()
                .any(|(_, v)| v == "Bearer old-access"));
            f.restart();
            f.push(401, "{}");
            assert_eq!(f.query().str_at("error_code"), Some("reauth_required"));
            f.assert_posts(&["old-refresh"]);
        }
    }

    #[test]
    fn missing_or_expired_pending_access_only_exchanges_the_new_refresh() {
        for missing in [true, false] {
            let f = Rotation::new();
            if missing {
                f.push(401, "{}");
                f.push(200, r#"{"refresh_token":"new-refresh"}"#);
                assert_eq!(f.query().str_at("error_code"), Some("schema"));
            } else {
                f.rotate(503, "{}");
                f.push(401, "{}");
            }
            f.assert_pending();
            f.clock.advance(120);
            f.push(
                200,
                r#"{"access_token":"final-access","refresh_token":"final-refresh"}"#,
            );
            f.push(200, USAGE);
            assert_eq!(f.query().bool_at("ok"), Some(true));
            let requests = f.http.requests();
            let posts: Vec<_> = requests.iter().filter(|r| r.method == "POST").collect();
            assert_eq!(posts.len(), 2);
            assert!(
                Json::parse_bytes(&posts[1].body)
                    .unwrap()
                    .str_at("refresh_token")
                    == Some("new-refresh")
            );
            assert!(!f.pending.exists() && f.spent());
        }
    }
}
