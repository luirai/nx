use super::*;

impl<'a, H: HttpPort + ?Sized, C: Clock + ?Sized> QuotaNet<'a, H, C> {
    #[cfg(windows)]
    pub(crate) fn reset_details(&self, email: &str, current: bool, cancel: &CancelFlag) -> Json {
        let now = self.clock.now_unix();
        let store = &self.state.store;
        let result = (|| {
            let path = if current {
                store.auth_path().to_path_buf()
            } else {
                store
                    .snapshot_path(email)
                    .map_err(|_| Failure::code_str("credential_unreadable"))?
            };
            let (raw, before) = store
                .read_credential_file_with_fingerprint(&path)
                .map_err(|_| Failure::code_str("credential_unreadable"))?;
            let document = credential_document(&raw)
                .map_err(|_| Failure::code_str("credential_unreadable"))?;
            if !document.email.eq_ignore_ascii_case(email)
                || document.workspace != document.account_id
                || document.account_id.is_empty()
            {
                return Err(Failure::code_str("identity_mismatch"));
            }
            let credential = credential_fingerprint(&raw)
                .map_err(|_| Failure::code_str("credential_unreadable"))?;
            for scope in ["quota_high", "reset_credits"] {
                let status =
                    policy_status(self.state, now as f64, email, &credential, false, scope)
                        .map_err(|_| Failure::policy_unavailable(true))?;
                if !status.ready {
                    return Err(Failure::code_str("deferred"));
                }
            }
            check_delivery(&path, &before, Some(cancel))?;
            let deadline = self.clock.monotonic_ms() + QUOTA_BUDGET_MS;
            let request = HttpRequest {
                method: "GET".into(),
                url: format!("{BASE_URL}{RESET_DETAIL_ENDPOINT}"),
                headers: quota_headers(&document.access_token, &document.account_id),
                body: Vec::new(),
            };
            let detail = self
                .send_with_cancel(
                    &request,
                    "reset_credits",
                    deadline,
                    Some(cancel),
                    Some(&mut || {}),
                )
                .and_then(|response| {
                    decode_json_response(response, "reset_credits", self.clock.now_unix())
                });
            check_delivery(&path, &before, Some(cancel))?;
            let detail = detail.map_err(|failure| {
                let scope = if failure.code.as_str() == Some("reauth_required") {
                    "account"
                } else {
                    "reset_credits"
                };
                self.record_failure(
                    email,
                    &credential,
                    &failure,
                    scope,
                    self.clock.now_unix() as f64,
                )
            })?;
            Ok(view! {
                ok: true, banked_resets: banked_resets(&detail),
                reset_details_fetched_at: self.clock.now_unix(),
            })
        })();
        result.unwrap_or_else(|failure: Failure| failure.to_json(email, now, false))
    }

    pub fn consume_reset(&self, email: &str, credit_id: &str, request_id: &str) -> Json {
        let now_i = self.clock.now_unix();
        if credit_id.is_empty() || credit_id.chars().count() > 256 {
            return reset_error("reset_credit", "请刷新重置详情后再使用");
        }
        let Some(mut request_id) = normalize_uuid(request_id) else {
            return reset_error("reset_request", "重置确认已失效，请重新确认");
        };
        let store = &self.state.store;
        let current = store.current_account();
        let path = if current
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case(email))
        {
            store.auth_path().to_path_buf()
        } else {
            match store.snapshot_path(email) {
                Ok(path) => path,
                Err(_) => {
                    return reset_error("identity_mismatch", "账号本地登录信息不完整，请重新登录")
                }
            }
        };
        let (raw, original_fp) = match store.read_credential_file_with_fingerprint(&path) {
            Ok(value) => value,
            Err(_) => {
                return reset_error("identity_mismatch", "账号本地登录信息不完整，请重新登录")
            }
        };
        let document = match credential_document(&raw) {
            Ok(document) => document,
            Err(_) => {
                return reset_error("identity_mismatch", "账号本地登录信息不完整，请重新登录")
            }
        };
        let Ok((who, workspace)) = strict_login_identity(&raw) else {
            return reset_error("identity_mismatch", "账号本地登录信息不完整，请重新登录");
        };
        if !who.eq_ignore_ascii_case(email)
            || workspace.trim().is_empty()
            || document.workspace != workspace
            || document.account_id != workspace
            || document.access_token.trim().is_empty()
        {
            return reset_error("identity_mismatch", "账号本地登录信息不完整，请重新登录");
        }
        let key = credential_identity_key(&raw, email).unwrap_or_default();
        if key.is_empty() {
            return reset_error("identity_mismatch", "账号本地登录信息不完整，请重新登录");
        }
        let attempt_id = nx_vault::random_hex(16);
        let (previous, other_pending) = match with_reset_records_lock(store, |records_path| {
            let records = read_reset_records(records_path)?;
            let previous = records.get(key.as_str()).cloned().unwrap_or(Json::Null);
            let other_pending = records.as_object().is_some_and(|entries| {
                entries.iter().any(|(record_key, record)| {
                    record_key != &key && record.str_at("status") == Some("pending")
                })
            });
            Ok((previous, other_pending))
        }) {
            Ok(value) => value,
            Err(error) => return reset_error("reset_state", &error),
        };
        if previous.str_at("status") == Some("complete")
            && previous.str_at("request_id") == Some(request_id.as_str())
        {
            if previous.str_at("credit_id") != Some(credit_id) {
                return reset_error("reset_request", "重置确认与所选次数不匹配");
            }
            let outcome = previous.str_at("outcome").unwrap_or("reset").to_owned();
            return reset_success(&outcome);
        }
        let retrying = previous.str_at("status") == Some("pending");
        if other_pending {
            return reset_error(
                "reset_pending",
                "另一个账号有未确认的重置结果，请先恢复该账号后点击重试",
            );
        }
        if retrying {
            if previous.str_at("credit_id") != Some(credit_id) {
                return reset_error("reset_pending", "请先重试上一次尚未确认的重置");
            }
            if let Some(stored) = previous.str_at("request_id") {
                request_id = stored.to_owned();
            } else {
                return reset_error("reset_state", "重置记录无法读取，请检查本地文件");
            }
        }
        let timeout_seconds = query_timeout(store);
        let deadline_ms = self
            .clock
            .monotonic_ms()
            .saturating_add((timeout_seconds * 1000.0) as u64);
        let bank = match self.reset_read(
            email,
            &path,
            &original_fp,
            &document.access_token,
            &document.account_id,
            deadline_ms,
            now_i,
        ) {
            Ok(bank) => bank,
            Err(failure) => {
                let code = failure.error_code.clone();
                let message = failure.message;
                return reset_error(code, &message);
            }
        };
        self.state.notify_reset_sync("reset_read_done");
        if !retrying {
            let available = bank
                .get("credits")
                .and_then(Json::as_array)
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row.str_at("id") == Some(credit_id)
                            && row.str_at("status") == Some("available")
                    })
                });
            if !available {
                return reset_error("reset_credit", "这次重置已不可用，请刷新详情");
            }
        }
        let decision = match with_reset_records_lock(store, |records_path| {
            let mut records = read_reset_records(records_path)?;
            let current_previous = records.get(key.as_str()).cloned().unwrap_or(Json::Null);
            if current_previous.str_at("status") == Some("complete")
                && current_previous.str_at("request_id") == Some(request_id.as_str())
            {
                if current_previous.str_at("credit_id") != Some(credit_id) {
                    return Ok(PendingDecision::RequestMismatch);
                }
                let outcome = current_previous
                    .str_at("outcome")
                    .unwrap_or("reset")
                    .to_owned();
                return Ok(PendingDecision::Complete(outcome));
            }
            let other_pending = records.as_object().is_some_and(|entries| {
                entries.iter().any(|(record_key, record)| {
                    record_key != &key && record.str_at("status") == Some("pending")
                })
            });
            if other_pending {
                return Ok(PendingDecision::Blocked);
            }
            if current_previous.str_at("status") == Some("pending") {
                if current_previous.str_at("credit_id") != Some(credit_id) {
                    return Ok(PendingDecision::Blocked);
                }
                let stored = current_previous
                    .str_at("request_id")
                    .ok_or_else(|| "重置记录无法读取，请检查本地文件".to_owned())?
                    .to_owned();
                // Claim ownership of the reused pending record before any
                // dispatch so the original creator can never delete it.
                let mut record = current_previous;
                record.set("owner", Json::from(attempt_id.clone()));
                records.set(key.as_str(), record);
                write_reset_records(records_path, &records)?;
                self.state.notify_reset_sync("ownership_transferred");
                return Ok(PendingDecision::Post {
                    request_id: stored,
                    created: false,
                });
            }
            let record = view! {
                credit_id: credit_id, request_id: request_id.clone(), status: "pending",
                at: Json::Int(now_i), owner: attempt_id.clone(),
            };
            records.set(key.as_str(), record);
            write_reset_records(records_path, &records)?;
            Ok(PendingDecision::Post {
                request_id: request_id.clone(),
                created: true,
            })
        }) {
            Ok(value) => value,
            Err(error) => return reset_error("reset_state", &error),
        };
        let (post_request_id, created_pending) = match decision {
            PendingDecision::Post {
                request_id,
                created,
            } => (request_id, created),
            PendingDecision::Complete(outcome) => return reset_success(&outcome),
            PendingDecision::Blocked => {
                return reset_error(
                    "reset_pending",
                    "另一个账号有未确认的重置结果，请先恢复该账号后点击重试",
                )
            }
            PendingDecision::RequestMismatch => {
                return reset_error("reset_request", "重置确认与所选次数不匹配")
            }
        };
        let consume_request = HttpRequest {
            method: "POST".to_owned(),
            url: format!("{BASE_URL}{RESET_CONSUME_ENDPOINT}"),
            headers: {
                let mut headers = quota_headers(&document.access_token, &document.account_id);
                headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
                headers
            },
            body: view! { credit_id: credit_id, redeem_request_id: post_request_id.clone() }
                .to_compact()
                .unwrap_or_default()
                .into_bytes(),
        };
        self.state.notify_reset_sync("pre_send_check");
        // Re-verify the credential fingerprint immediately before the POST.
        if store.raw_fingerprint(&path).as_deref() != Some(original_fp.as_str()) {
            if created_pending {
                let _ = release_owned_pending_reset(store, &key, &post_request_id, &attempt_id);
            }
            return reset_error("identity_mismatch", "账号信息已变化，请重新打开详情");
        }
        let response = match self.send_request(&consume_request, "reset_credits", deadline_ms) {
            Ok(response) => response,
            Err(_) => return reset_error("reset_uncertain", "重置结果未确认，请点击重试"),
        };
        if (300..400).contains(&response.status) || response.body.len() > MAX_RESPONSE_BYTES {
            return reset_error("reset_uncertain", "重置结果未确认，请点击重试");
        }
        let outcome = Json::parse_bytes(&response.body)
            .ok()
            .and_then(|value| value.str_at("code").map(str::to_owned))
            .filter(|code| RESET_OUTCOMES.contains(&code.as_str()));
        let Some(outcome) = outcome else {
            return reset_error("reset_uncertain", "重置结果未确认，请点击重试");
        };
        // Never deliver a success result once the credential changed before or
        // during delivery, and never ignore the follow-up verification.
        if store.raw_fingerprint(&path).as_deref() != Some(original_fp.as_str()) {
            return reset_error("identity_mismatch", "账号信息已变化，请重新打开详情");
        }
        if let Err(failure) = self.reset_read(
            email,
            &path,
            &original_fp,
            &document.access_token,
            &document.account_id,
            deadline_ms,
            now_i,
        ) {
            if failure.error_code.as_str() == Some("identity_mismatch") {
                return reset_error(failure.error_code, &failure.message);
            }
        }
        if store.raw_fingerprint(&path).as_deref() != Some(original_fp.as_str()) {
            return reset_error("identity_mismatch", "账号信息已变化，请重新打开详情");
        }
        if let Err(error) = with_reset_records_lock(store, |records_path| {
            let mut records = read_reset_records(records_path)?;
            let Some(record) = records.get_mut(key.as_str()) else {
                return Err("重置记录无法保存，请检查本地文件".to_owned());
            };
            if record.str_at("request_id") != Some(post_request_id.as_str()) {
                return Err("重置记录无法保存，请检查本地文件".to_owned());
            }
            record.set("status", Json::from("complete"));
            record.set("outcome", Json::from(outcome.clone()));
            write_reset_records(records_path, &records)
        }) {
            return reset_error("reset_state", &error);
        }
        reset_success(&outcome)
    }

    #[allow(clippy::too_many_arguments)]
    fn reset_read(
        &self,
        email: &str,
        path: &Path,
        expected_fingerprint: &str,
        token: &str,
        account_id: &str,
        deadline_ms: u64,
        now_i: i64,
    ) -> Result<Json, ResetReadError> {
        let usage = self
            .http_get_json(PRIMARY_ENDPOINT, token, account_id, deadline_ms)
            .map_err(|failure| ResetReadError {
                error_code: failure.code,
                message: message_for_code_placeholder(),
            })?;
        if usage.get("account_id").and_then(Json::as_str) != Some(account_id)
            || !usage
                .get("email")
                .and_then(Json::as_str)
                .is_some_and(|value| value.eq_ignore_ascii_case(email))
        {
            return Err(ResetReadError {
                error_code: Json::from("identity_mismatch"),
                message: "查询账号身份不匹配".to_owned(),
            });
        }
        if self.state.store.raw_fingerprint(path).as_deref() != Some(expected_fingerprint) {
            return Err(ResetReadError {
                error_code: Json::from("identity_mismatch"),
                message: "账号信息已变化，请重新打开详情".to_owned(),
            });
        }

        let changed = |failure: Failure| ResetReadError {
            error_code: failure.code,
            message: "账号信息已变化，请重新打开详情".to_owned(),
        };
        rate_limit(&usage).map_err(changed)?;

        let bank = self
            .http_get_json(RESET_DETAIL_ENDPOINT, token, account_id, deadline_ms)
            .map_err(changed)?;
        let value = normalize_limits(&usage, email, now_i).map_err(changed)?;
        if value.bool_at("ok") != Some(true)
            || self.state.store.raw_fingerprint(path).as_deref() != Some(expected_fingerprint)
        {
            return Err(ResetReadError {
                error_code: Json::from("identity_mismatch"),
                message: "账号信息已变化，请重新打开详情".to_owned(),
            });
        }
        Ok(bank)
    }
}

struct ResetReadError {
    error_code: Json,
    message: String,
}

pub(super) fn fatal_reset_code(code: &Json) -> bool {
    matches!(
        code.as_str(),
        Some("reauth_required" | "identity_mismatch" | "cancelled")
    ) || code == &Json::Int(401)
}

fn reset_error(code: impl Into<Json>, message: &str) -> Json {
    let code = code.into();
    view! {ok: false, error_code: code, error: message}
}

fn reset_success(outcome: &str) -> Json {
    let message = match outcome {
        "reset" | "already_redeemed" => "额度已重置",
        "nothing_to_reset" => "当前额度无需重置",
        "no_credit" => "没有可用的重置次数",
        _ => "重置结果未确认，请点击重试",
    };
    view! { ok: true, outcome: outcome, message: message }
}

fn normalize_uuid(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let hex: String = trimmed
        .chars()
        .filter(|ch| *ch != '-')
        .collect::<String>()
        .to_ascii_lowercase();
    if hex.len() != 32 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    if trimmed.contains('-')
        && !(trimmed.len() == 36
            && trimmed.as_bytes()[8] == b'-'
            && trimmed.as_bytes()[13] == b'-'
            && trimmed.as_bytes()[18] == b'-'
            && trimmed.as_bytes()[23] == b'-')
    {
        return None;
    }
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

enum PendingDecision {
    Post { request_id: String, created: bool },
    Complete(String),
    Blocked,
    RequestMismatch,
}

static RESET_RECORDS_LOCK: Mutex<()> = Mutex::new(());

fn with_reset_records_lock<T>(
    store: &Store,
    work: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    let _process = RESET_RECORDS_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let lock_path = store.data_dir().join(".reset-attempts.lock");
    let mut last_error = None;
    for delay_ms in [0u64, 1, 2, 5, 10, 20, 40, 80] {
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
        match atomic::exclusive_file_lock(&lock_path) {
            Ok(_lock) => {
                let records_path = store.data_dir().join("reset-attempts.json");
                return work(&records_path);
            }
            Err(error) => last_error = Some(error),
        }
    }
    let _ = last_error;
    Err("重置记录无法保存，请检查本地文件".to_owned())
}

/// Release a pending reset attempt only when this exact attempt created the
/// record and still exclusively owns it. A reused or dispatched pending
/// record is kept fail-closed.
pub fn release_owned_pending_reset(
    store: &Store,
    key: &str,
    request_id: &str,
    attempt_id: &str,
) -> bool {
    let mut removed = false;
    let result = with_reset_records_lock(store, |records_path| {
        let mut records = read_reset_records(records_path)?;
        let owned = records.get(key).is_some_and(|record| {
            record.str_at("status") == Some("pending")
                && record.str_at("request_id") == Some(request_id)
                && record.str_at("owner") == Some(attempt_id)
        });
        if owned {
            records.remove(key);
            write_reset_records(records_path, &records)?;
            removed = true;
        }
        Ok(())
    });
    result.is_ok() && removed
}

fn read_reset_records(path: &Path) -> Result<Json, String> {
    let raw = match fs::read(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Json::Object(Vec::new()))
        }
        Err(_) => return Err("重置记录无法读取，请检查本地文件".to_owned()),
    };
    if raw.len() > MAX_POLICY_BYTES {
        return Err("重置记录无法读取，请检查本地文件".to_owned());
    }
    let document =
        Json::parse_bytes(&raw).map_err(|_| "重置记录无法读取，请检查本地文件".to_owned())?;
    let Some(entries) = document.as_object() else {
        return Err("重置记录无法读取，请检查本地文件".to_owned());
    };
    if entries
        .iter()
        .any(|(_, value)| !matches!(value, Json::Object(_)))
    {
        return Err("重置记录无法读取，请检查本地文件".to_owned());
    }
    Ok(document)
}

fn write_reset_records(path: &Path, records: &Json) -> Result<(), String> {
    let bytes = records
        .to_bytes()
        .map_err(|_| "重置记录无法保存，请检查本地文件".to_owned())?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "重置记录无法保存，请检查本地文件".to_owned())?;
    }
    atomic::atomic_replace(path, &bytes, true)
        .map_err(|_| "重置记录无法保存，请检查本地文件".to_owned())
}
