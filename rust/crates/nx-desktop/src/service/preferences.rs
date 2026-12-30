use super::Service;
use nx_vault::account_date::valid_date;
use nx_vault::json::Json;
use nx_vault::settings::{preference_keys, settings_from_state, valid_setting};
const STORE_ERROR: &str = "无法保存设置，请检查数据目录";

impl Service {
    pub(super) fn change_meta(&mut self, method: &str, args: &[Json]) -> Json {
        match self.save_meta(method, args) {
            Ok(meta) => {
                self.bump_revision();
                Json::object([("ok", Json::Bool(true)), ("meta", meta)])
            }
            Err(error) => Json::object([("ok", Json::Bool(false)), ("error", Json::from(error))]),
        }
    }
    fn save_meta(&self, method: &str, args: &[Json]) -> Result<Json, &'static str> {
        let store = self.store.as_ref().ok_or(STORE_ERROR)?;
        let email = args.first().and_then(Json::as_str).ok_or("账号不存在")?;
        let patch = if method == "set_account_meta" {
            Json::object([
                ("alias", args.get(1).cloned().unwrap_or(Json::from(""))),
                (
                    "subscription_date",
                    args.get(2).cloned().unwrap_or(Json::Null),
                ),
            ])
        } else {
            args.get(1).cloned().ok_or("请指定要修改的字段")?
        };
        let entries = patch
            .as_object()
            .filter(|v| !v.is_empty())
            .ok_or("账号信息字段不合法")?;
        let _account =
            nx_vault::exclusive_store_lock(store.snapshots_dir()).map_err(|_| STORE_ERROR)?;
        if !store
            .read_accounts()
            .map_err(|_| STORE_ERROR)?
            .iter()
            .any(|s| s == email)
        {
            return Err("账号不存在");
        }
        let mut meta = store.update_state_with(
            None,
            |state, _| {
                let mut all = state
                    .get("account_meta")
                    .cloned()
                    .unwrap_or(Json::Object(vec![]));
                let mut meta = all.get(email).cloned().unwrap_or(Json::Object(vec![]));
                if all.as_object().is_none() || meta.as_object().is_none() {
                    return Err(STORE_ERROR);
                }
                for (k, v) in entries {
                    let value = match (k.as_str(), v) {
                        ("alias", Json::Str(s)) if valid_alias(s) => Json::from(s.trim()),
                        ("alias", _) => return Err("昵称最多 24 个可显示字符"),
                        ("subscription_date", Json::Null) => Json::Null,
                        ("subscription_date", Json::Str(s)) if s.is_empty() => Json::Null,
                        ("subscription_date", Json::Str(s)) if valid_date(s) => v.clone(),
                        ("subscription_date", _) => return Err("请输入有效的到期日期"),
                        _ => return Err("账号信息字段不合法"),
                    };
                    meta.set(k, value);
                }
                all.set(email, meta.clone());
                state.set("account_meta", all);
                Ok(meta)
            },
            |_| STORE_ERROR,
        )?;
        meta.set("membership_expiry", store.membership_expiry(email, &meta));
        Ok(meta)
    }
    pub(super) fn change_preferences(&mut self, method: &str, args: &[Json]) -> Json {
        match self.save_preferences(method, args) {
            Ok(()) => Json::object([("ok", Json::Bool(true))]),
            Err(error) => Json::object([("ok", Json::Bool(false)), ("error", Json::from(error))]),
        }
    }

    // Desktop and phone share a lock. Patch only requested keys, preserving
    // newer fields and refusing to overwrite malformed data with defaults.
    pub(super) fn save_preferences(
        &mut self,
        method: &str,
        args: &[Json],
    ) -> Result<(), &'static str> {
        let store = self.store.as_ref().ok_or(STORE_ERROR)?;
        let autostart = args
            .first()
            .and_then(|v| v.bool_at("autostart"))
            .filter(|_| method == "set_preferences");
        #[cfg(windows)]
        use crate::shell::{RegistryPort, Win32Registry};
        #[cfg(windows)]
        let exe = if autostart.is_some() {
            crate::updater::installed_path(store.root()).map_err(|_| "无法确认安装位置")?
        } else {
            std::path::PathBuf::new()
        };
        let current = store.update_state_with(
            None,
            |state, _| {
                let mut settings = state
                    .get("settings")
                    .cloned()
                    .unwrap_or(Json::Object(vec![]));
                if settings.as_object().is_none() {
                    return Err(STORE_ERROR);
                }
                if method == "set_preferences" {
                    for (key, value) in args
                        .first()
                        .and_then(Json::as_object)
                        .ok_or("设置格式不合法")?
                    {
                        if !preference_keys().any(|allowed| allowed == key)
                            || !valid_setting(key, value)
                        {
                            return Err("设置项或值不合法");
                        }
                        settings.set(key, value.clone());
                    }
                } else {
                    let email = args
                        .first()
                        .and_then(Json::as_str)
                        .ok_or("账号设置不合法")?;
                    let enabled = args
                        .get(1)
                        .and_then(Json::as_bool)
                        .ok_or("账号设置不合法")?;
                    if !store
                        .read_accounts()
                        .map_err(|_| STORE_ERROR)?
                        .iter()
                        .any(|s| s == email)
                    {
                        return Err("账号不在清单中");
                    }
                    let (key, include) = match method {
                        "set_auto_relay_account" => {
                            if enabled
                                && !self
                                    .public_accounts()
                                    .as_array()
                                    .unwrap_or_default()
                                    .iter()
                                    .any(|row| {
                                        row.str_at("email") == Some(email)
                                            && row
                                                .str_at("plan")
                                                .is_some_and(nx_vault::quota::relay_plan_supported)
                                    })
                            {
                                return Err("该账号暂不支持自动接力");
                            }
                            ("auto_relay_excluded", !enabled)
                        }
                        "set_early_anchor_account" => {
                            let raw = store.read_snapshot(email).map_err(|_| "无法确认账号套餐")?;
                            let doc = Json::parse_bytes(&raw).map_err(|_| "无法确认账号套餐")?;
                            let claims = crate::vault_store::token_claims(&doc);
                            if claims
                                .get_path(&["https://api.openai.com/auth", "chatgpt_plan_type"])
                                .and_then(Json::as_str)
                                != Some("plus")
                            {
                                return Err("提前计时适用于 Plus 账号");
                            }
                            ("early_anchor_accounts", enabled)
                        }
                        _ => return Err("设置项不合法"),
                    };
                    let mut members = std::collections::BTreeSet::new();
                    if let Some(list) = settings.get(key) {
                        for member in list.as_array().ok_or(STORE_ERROR)? {
                            let name = member.as_str().ok_or(STORE_ERROR)?;
                            if name != email {
                                members.insert(name.to_owned());
                            }
                        }
                    }
                    if include {
                        members.insert(email.to_owned());
                    }
                    settings.set(
                        key,
                        Json::Array(members.into_iter().map(Json::from).collect()),
                    );
                }
                state.set("settings", settings);
                #[cfg(windows)]
                if let Some(enable) = autostart {
                    if self.updates.is_none() || std::env::current_exe().ok().as_ref() != Some(&exe)
                    {
                        return Err("请从安装目录运行后修改开机自启");
                    }
                    Win32Registry
                        .configure_autostart(&exe, enable)
                        .map_err(|_| "无法修改开机自启")?;
                }
                #[cfg(not(windows))]
                if autostart.is_some() {
                    return Err("当前系统不支持开机自启");
                }

                let mut current = settings_from_state(state);
                current.set(
                    "relay_pick",
                    state.get("relay_pick").cloned().unwrap_or(Json::Null),
                );
                Ok(current)
            },
            |_code| {
                #[cfg(windows)]
                if autostart.is_some()
                    && matches!(_code, "state_write_failed" | "invalid_state_encoding")
                {
                    let _ = Win32Registry.configure_autostart(
                        &exe,
                        self.settings.bool_at("autostart").unwrap_or(false),
                    );
                }
                STORE_ERROR
            },
        )?;
        self.cancel_bot_poll();
        self.settings = current;
        #[cfg(windows)]
        self.invalidate_quota_roster();
        Ok(())
    }
}

fn valid_alias(s: &str) -> bool {
    s.trim().chars().count() <= 24
        && !s.chars().any(|c| {
            c.is_control()
                || matches!(c,
                    '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
                    '\u{2060}'..='\u{206f}' | '\u{feff}'
                )
        })
}

#[test]
fn relay_preferences_round_trip_and_legacy_defaults() {
    use super::{Ports, Store};
    use nx_vault::settings::{read_state, RelayPolicy};
    let root = std::env::temp_dir().join(format!("nx-policy-{}", nx_vault::random_hex(8)));
    let store = Store::new(root.join("store"), root.join("codex")).unwrap();
    store.ensure_layout().unwrap();
    let path = store.state_path();
    store
        .update_state(|state| {
            state.set("settings", Json::object([("auto_relay", true.into())]));
            Ok(())
        })
        .unwrap();
    let load = || RelayPolicy::enabled(&settings_from_state(&read_state(&path).unwrap())).unwrap();
    let old = load();
    assert!(old.prefer_plus_over_pro && old.balance_quota);
    assert_eq!((old.pro_reserve_percent, old.balance_gap_percent), (80, 5));
    let mut service = Service::with_ports(Ports::headless()).with_store(store);
    service
        .save_preferences(
            "set_preferences",
            &[Json::object([
                ("prefer_plus_over_pro", false.into()),
                ("pro_reserve_percent", Json::Int(0)),
                ("balance_gap_percent", Json::Int(12)),
            ])],
        )
        .unwrap();
    for (key, n) in [
        ("balance_gap_percent", 0),
        ("balance_gap_percent", 51),
        ("pro_reserve_percent", -1),
        ("pro_reserve_percent", 96),
        ("prefer_plus_over_pro", 1),
    ] {
        assert!(service
            .save_preferences("set_preferences", &[Json::object([(key, Json::Int(n))])])
            .is_err());
    }
    let saved = load();
    assert!(!saved.prefer_plus_over_pro);
    assert_eq!(
        (saved.pro_reserve_percent, saved.balance_gap_percent),
        (0, 12)
    );
    drop(service);
    std::fs::remove_dir_all(root).unwrap();
}
