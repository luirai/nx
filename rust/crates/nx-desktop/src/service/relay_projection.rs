use super::*;

impl Service {
    pub(super) fn relay_view(&self) -> RelayView {
        self.relay_projection(self.read_account_rows(), true)
    }

    pub(super) fn relay_projection(
        &self,
        roster: Option<(Json, Option<String>)>,
        clear_invalid: bool,
    ) -> RelayView {
        use nx_vault::quota::{
            automatic_targets, invalid_relay_pick, relay_candidates, AccountQuota,
        };
        use operations::RelaySnapshot;
        let accounts_readable = roster.is_some();
        let (accounts, active) = roster.unwrap_or_else(|| (Json::Array(vec![]), None));
        let current = active.as_deref();
        let rows = accounts.as_array().unwrap_or_default();
        let origin_key = self.store.as_ref().and_then(|store| {
            nx_vault::credential::credential_facts(store.auth_path())?.account_key
        });
        let quotas: Vec<_> = rows
            .iter()
            .filter(|row| row.bool_at("identity_verified") == Some(true))
            .filter_map(AccountQuota::from_json)
            .filter(|quota| {
                Some(quota.email.as_str()) == current
                    || origin_key.is_none()
                    || quota.identity_key.as_deref() != origin_key.as_deref()
            })
            .collect();
        let excluded: Vec<_> = self
            .settings
            .get("auto_relay_excluded")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_owned)
            .collect();
        let now = self.ports.clock.now_unix() as f64;
        let state = self
            .store
            .as_ref()
            .and_then(|store| nx_vault::settings::read_state(&store.state_path()).ok());
        let mut pending_pick = None;
        let mut retry_pick = false;
        let picked = state
            .as_ref()
            .and_then(|state| state.get("relay_pick"))
            .or_else(|| self.settings.get("relay_pick"))
            .and_then(Json::as_str)
            .filter(|pick| {
                let row = rows.iter().find(|row| row.str_at("email") == Some(pick));
                let reason = match row {
                    _ if !accounts_readable => {
                        pending_pick = Some(*pick);
                        return false;
                    }
                    _ if Some(*pick) == current => Some("current_account"),
                    None => Some("account_removed"),
                    Some(_) if excluded.iter().any(|email| email == pick) => Some("excluded"),
                    Some(row) => {
                        let snapshot =
                            self.store.as_ref().map_or(RelaySnapshot::Invalid, |store| {
                                operations::relay_snapshot_digest(
                                    store,
                                    pick,
                                    origin_key.as_deref(),
                                )
                            });
                        match snapshot {
                            RelaySnapshot::Invalid => Some("credential_unavailable"),
                            RelaySnapshot::Unreadable => {
                                pending_pick = Some(*pick);
                                retry_pick = true;
                                return false;
                            }
                            RelaySnapshot::Ready(_)
                                if row.str_at("plan").is_some_and(|plan| {
                                    plan != "unknown"
                                        && !nx_vault::quota::relay_plan_supported(plan)
                                }) =>
                            {
                                Some("unsupported_plan")
                            }
                            RelaySnapshot::Ready(_)
                                if row.str_at("error_code") == Some("reauth_required")
                                    || matches!(row.int_at("error_code"), Some(401 | 403)) =>
                            {
                                Some("credential_unavailable")
                            }
                            RelaySnapshot::Ready(_)
                                if row.get("fetched_at").is_none()
                                    && row.get("error_code").is_none()
                                    && row.bool_at("identity_verified") != Some(true) =>
                            {
                                pending_pick = Some(*pick);
                                return false;
                            }
                            RelaySnapshot::Ready(_) => {
                                invalid_relay_pick(pick, &quotas, current, &excluded, now)
                            }
                        }
                    }
                };
                if let Some(reason) = reason {
                    if operations::pending_relay_proof(reason) {
                        // Keep the account in the next-up refresh lane, outside
                        // the verified candidates until a fresh proof arrives.
                        pending_pick = Some(*pick);
                        return false;
                    }
                    if let Some(store) = self.store.as_ref().filter(|_| clear_invalid) {
                        operations::clear_invalid_relay_pick(store, pick, reason);
                    }
                    false
                } else {
                    true
                }
            });
        let mut order = relay_candidates(&quotas, current, &[], now, None);
        let proactive = nx_vault::settings::RelayPolicy::enabled(&self.settings)
            .filter(|_| current.is_some_and(|email| !excluded.iter().any(|e| e == email)));
        let early = proactive.and_then(|policy| {
            automatic_targets(&quotas, current, &excluded, picked, Some(policy), now, None)
                .into_iter()
                .next()
        });
        if let Some(i) = order
            .iter()
            .position(|&i| Some(&quotas[i].email) == early.as_ref())
        {
            order[..=i].rotate_right(1);
        }
        if let Some(pick) = picked {
            if let Some(i) = order.iter().position(|&i| quotas[i].email == pick) {
                order[..=i].rotate_right(1);
            }
        }
        let recommended = picked.or_else(|| {
            order
                .iter()
                .map(|&i| &quotas[i].email)
                .find(|e| !excluded.contains(e))
                .map(String::as_str)
        });
        let automatic = current
            .filter(|e| !excluded.iter().any(|x| x == e))
            .and_then(|e| {
                automatic_targets(&quotas, Some(e), &excluded, picked, None, now, None)
                    .into_iter()
                    .next()
            });
        let automatic = early.clone().or(automatic);
        let relay_hint = if picked.is_some() {
            "picked"
        } else if early.is_some() {
            "ready"
        } else if proactive.is_some()
            && quotas.iter().any(|q| {
                Some(q.email.as_str()) == current && q.relay_plan() == "pro" && q.paid_target(now)
            })
        {
            "threshold"
        } else {
            ""
        };
        let updated = rows
            .iter()
            .filter_map(|v| v.number_at("fetched_at"))
            .filter(|&ts| ts > 0.0 && ts <= now + 60.0)
            .max_by(f64::total_cmp);
        RelayView {
            relay_hint: relay_hint.into(),
            recommended: recommended.map_or(Json::Null, Json::from),
            automatic: automatic.map_or(Json::Null, Json::from),
            order: Json::Array(
                order
                    .iter()
                    .map(|&i| Json::from(&quotas[i].email))
                    .collect(),
            ),
            updated: updated.map_or(Json::Null, Json::Float),
            picked: picked.or(pending_pick).map_or(Json::Null, Json::from),
            accounts,
            current: active,
            accounts_readable,
            retry_pick,
        }
    }

    pub(super) fn public_accounts(&self) -> Json {
        self.read_account_rows()
            .map_or_else(|| Json::Array(vec![]), |(rows, _)| rows)
    }

    // Resolve the active identity against the same list used to build the
    // rows. A failed read cannot establish that any account was removed.
    pub(super) fn portable_credential(
        store: &Store,
        email: &str,
        current: bool,
    ) -> Option<Vec<u8>> {
        let verified = |raw: Vec<u8>| {
            let doc = Json::parse_bytes(&raw).ok()?;
            let (who, portable) = operations::portable_login(&doc).ok()?;
            who.eq_ignore_ascii_case(email).then_some(portable)
        };
        current
            .then(|| store.read_live_raw().ok().and_then(verified))
            .flatten()
            .or_else(|| store.read_snapshot(email).ok().and_then(verified))
    }

    pub(super) fn read_account_rows(&self) -> Option<(Json, Option<String>)> {
        let Some(store) = self.store.as_ref() else {
            let emails = self
                .unreadable_store
                .as_ref()
                .and_then(|store| store.read_accounts().ok())
                .unwrap_or_default();
            return Some((
                Json::Array(
                    emails
                        .into_iter()
                        .map(|email| {
                            view! {
                                email: email, ok: false, credential_ready: false,
                                error_code: "credential_unreadable",
                                windows: Json::Array(Vec::new()),
                            }
                        })
                        .collect(),
                ),
                None,
            ));
        };
        let emails = store.read_accounts().ok()?;
        let current = match nx_vault::accounts::try_current_account(
            store.snapshots_dir(),
            store.auth_path(),
            &emails,
        ) {
            Ok(current) => current,
            // Defer the whole roster just as for an unreadable accounts.txt.
            Err(error) if nx_vault::credential::read_unavailable(&error) => return None,
            Err(_) => None,
        };
        let state = nx_vault::settings::read_state(&store.state_path()).ok();
        let meta = state
            .as_ref()
            .and_then(|value| value.get("account_meta"))
            .unwrap_or(&Json::Null);
        let cached_rows = state
            .as_ref()
            .and_then(|value| value.get("cache"))
            .and_then(|cache| cache.get("accounts"))
            .and_then(Json::as_array)
            .unwrap_or_default();
        let rows = Json::Array(
            emails
                .iter()
                .map(|email| {
                    let source = operations::usage::cached_quota(
                        store,
                        cached_rows,
                        self.quota_results.get(email),
                        email,
                        current.as_deref() == Some(email),
                    );

                    let mut row = AccountView::new(email, source.as_ref().unwrap_or(&Json::Null))
                        .desktop(self.quota_pending(email));
                    let account_meta = meta.get(email).unwrap_or(&Json::Null);
                    if let Some(created_at) = store.account_created_at(email, account_meta) {
                        row.set("created_at", Json::Float(created_at));
                    }
                    row.set(
                        "membership_expiry",
                        store.membership_expiry(email, account_meta),
                    );
                    if let Some(date) = account_meta.str_at("subscription_date") {
                        row.set("manual_subscription_date", date.into());
                    }
                    for key in ["alias", "subscription_date"] {
                        if let Some(value) = account_meta.get(key) {
                            if value.as_str().is_some_and(|text| !text.is_empty()) {
                                row.set(key, value.clone());
                            }
                        }
                    }
                    let active = current
                        .as_deref()
                        .is_some_and(|value| value.eq_ignore_ascii_case(email));
                    row.set(
                        "credential_ready",
                        Self::portable_credential(store, email, active)
                            .is_some()
                            .into(),
                    );
                    if active {
                        row.set("current", Json::Bool(true));
                    }
                    row
                })
                .collect(),
        );
        Some((rows, current))
    }
}
