//! Explicit bridge projections. Nested values require a named projector;
//! arbitrary cache fields never flow through to a client.
use super::{empty_agent_usage_report, Json};
use nx_vault::quota::QuotaWindow;

macro_rules! view {
    ($($key:ident: $value:expr),* $(,)?) => {
        Json::object([$( (stringify!($key),Json::from($value)) ),*])
    }
}
pub(crate) use view;

type Project = fn(&Json) -> Option<Json>;

fn scalar(v: &Json) -> Option<Json> {
    (!matches!(v, Json::Object(_) | Json::Array(_))).then(|| v.clone())
}
fn strings(v: &Json) -> Option<Json> {
    Some(Json::Array(
        v.as_array()?
            .iter()
            .filter_map(Json::as_str)
            .map(Json::from)
            .collect(),
    ))
}
fn array(value: &Json, project: Project) -> Json {
    Json::Array(
        value
            .as_array()
            .unwrap_or_default()
            .iter()
            .filter_map(project)
            .collect(),
    )
}

fn fields(source: &Json, keys: &str, nested: &[(&str, Project)]) -> Option<Json> {
    let entries = source.as_object()?;
    let fields = keys
        .split_ascii_whitespace()
        .map(|k| (k, scalar as Project))
        .chain(nested.iter().copied());
    Some(Json::Object(
        fields
            .filter_map(|(name, project)| {
                let (_, v) = entries.iter().find(|(key, _)| key == name)?;
                Some((name.to_owned(), project(v)?))
            })
            .collect(),
    ))
}

const PLATFORMS: &str = "codex antigravity dsh claude zcode opencode copilot gemini";
const SUMMARY: &str = "tokens reasoning input cached output undated cache_rate";

pub(super) fn project_usage_report(value: &Json) -> Json {
    let Some(out) = fields(
        value,
        "",
        &[
            ("available", |v| {
                v.as_object()?;
                Some(Json::Object(
                    PLATFORMS
                        .split_ascii_whitespace()
                        .filter_map(|k| Some((k.into(), v.bool_at(k)?.into())))
                        .collect(),
                ))
            }),
            ("rows", |v| Some(array(v, usage_row))),
            ("stats", stats),
            ("costs", costs),
            ("pending", |v| v.as_bool().map(Json::from)),
            ("total_tokens", scalar),
            ("daily", daily),
            ("period", period),
            ("device_usage", usage_row),
        ],
    ) else {
        return empty_agent_usage_report();
    };
    out
}
fn summary(v: &Json) -> Option<Json> {
    fields(
        v,
        SUMMARY,
        &[
            ("models", models),
            ("daily", daily),
            ("costs", costs),
            ("period", period),
        ],
    )
}
fn usage_row(v: &Json) -> Option<Json> {
    let mut out = fields(
        v,
        "id name label platform active archived included device_total grant_only cumulative_only
         route wallet_status wallet_at updated_at stale lifetime_tokens period_tokens",
        &[],
    )?;
    let mut totals = summary(v)?;
    let mut extra = fields(
        v,
        "",
        &[
            ("quota", quota),
            ("cumulative", summary),
            ("balances", |v| {
                Some(array(v, |b| fields(b, "currency amount", &[])))
            }),
            ("wallets", |v| {
                Some(array(v, |w| {
                    fields(w, "kind currency amount status updated_at", &[])
                }))
            }),
        ],
    )?;
    out.as_object_mut()?.append(totals.as_object_mut()?);
    out.as_object_mut()?.append(extra.as_object_mut()?);
    Some(out)
}
fn stats(v: &Json) -> Option<Json> {
    let columns: Vec<_> = PLATFORMS
        .split_ascii_whitespace()
        .map(|k| (k, summary as Project))
        .collect();
    let mut out = fields(v, "", &columns)?;
    if let Some(rows) = v.get("codex_accounts").and_then(Json::as_object) {
        out.set(
            "codex_accounts",
            Json::Object(
                rows.iter()
                    .filter(|(key, _)| {
                        key.len() == 64
                            && key
                                .bytes()
                                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    })
                    .filter_map(|(k, v)| Some((k.clone(), summary(v)?)))
                    .collect(),
            ),
        );
    }
    if let Some(models) = v.get("models").and_then(models) {
        out.set("models", models);
    }
    Some(out)
}

fn quota(v: &Json) -> Option<Json> {
    fn group(v: &Json) -> Option<Json> {
        fields(
            v,
            "name",
            &[("buckets", |v| {
                v.as_array()?;
                Some(array(v, |b| {
                    fields(b, "window remaining_fraction reset_time", &[])
                }))
            })],
        )
    }
    fields(
        v,
        "",
        &[
            ("groups", |v| {
                v.as_array()?;
                Some(array(v, group))
            }),
            ("updated_at", scalar),
            ("stale", scalar),
            ("source", |v| {
                matches!(v.as_str(), Some("agy" | "orca")).then(|| v.clone())
            }),
        ],
    )
}
fn costs(v: &Json) -> Option<Json> {
    const MONEY: &str = "currency price_version millionth_amount millionth_min amount amount_min amount_max pricing_status";
    Some(array(v, |r| {
        fields(r, MONEY, &[("unpriced_models", strings)])
    }))
}
fn models(v: &Json) -> Option<Json> {
    Some(array(v, |r| fields(r, "name tokens", &[])))
}
fn daily(v: &Json) -> Option<Json> {
    Some(array(v, |r| fields(r, "date tokens complete", &[])))
}
fn period(v: &Json) -> Option<Json> {
    fields(v, "start end span_days recorded_tokens days", &[])
}

pub(super) fn project_resume_details(v: &Json) -> Json {
    const GROUP: &str =
        "id origin target intended_target verified_account scheduled_at updated_at phase
        total done failed blocked delegated skipped superseded waiting seen";
    const ITEM: &str = "continuation_state thread_id turn_id route revision state status_label reason note updated_at
        history_expired title is_subagent parent_thread_id open_target retry_action can_ack intended_target
        verified_account account_unverified start_unverified";
    array(v, |g| {
        let mut out = fields(g, GROUP, &[])?;
        let items = g.get("items").unwrap_or(&Json::Null);
        out.set("items", array(items, |item| fields(item, ITEM, &[])));
        Some(out)
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Audience {
    Desktop,
    Controller,
    Viewer,
}

pub(crate) struct AccountView<'a> {
    pub email: &'a str,
    pub plan: &'a str,
    windows: &'a [Json],
    pub collected: i64,
    ok: Option<bool>,
    stale: bool,
    pub row: &'a Json,
}
impl<'a> AccountView<'a> {
    pub fn new(email: &'a str, row: &'a Json) -> Self {
        Self {
            email,
            row,
            plan: row.str_at("plan").unwrap_or("unknown"),
            windows: row
                .get("windows")
                .and_then(Json::as_array)
                .unwrap_or_default(),
            collected: super::mobile_ledger::captured(row),
            ok: row.bool_at("ok"),
            stale: row.bool_at("quota_retained") == Some(true)
                || row.bool_at("quota_legacy") == Some(true)
                || row.bool_at("identity_verified") == Some(false),
        }
    }
    pub fn windows(&self) -> impl Iterator<Item = QuotaWindow> + '_ {
        self.windows.iter().filter_map(QuotaWindow::from_json)
    }
    pub fn stale(&self, now: u64) -> bool {
        self.stale
            || self.ok == Some(false)
            || self.collected <= 0
            || now.saturating_sub(self.collected as u64) > 600
            || (self.ok == Some(true) && self.collected as u64 > now.saturating_add(60))
    }
    pub(super) fn desktop(&self, pending: bool) -> Json {
        let mut row = view! {email: self.email, ok: false, err: "等待首次查询", windows: Vec::<Json>::new(), plan: "unknown"};
        if pending {
            row.set("quota_pending", true.into());
        }
        // Preserve explicit nulls and scalar types, including textual balances.

        const QUOTA: &str = "ok err error_code plan windows credits credit_info credits_declared allowed limit_reached
            reject_reason banked_resets bucket other_buckets fetched_at attempted_at quota_sent_at paused locked
            retry_at identity_verified identity_key quota_credential quota_retained quota_failures quota_legacy";
        for key in QUOTA.split_ascii_whitespace() {
            let Some(value) = self.row.get(key) else {
                continue;
            };
            let public = match key {
                "windows" | "credit_info" | "banked_resets" if value.is_null() => Some(Json::Null),
                "windows" => Some(array(value, |w| {
                    fields(w, "label duration_mins used resets_at", &[])
                })),
                "credit_info" => fields(value, "status balance", &[]),
                "banked_resets" => fields(
                    value,
                    "available_count",
                    &[("items", |items| {
                        if items.is_null() {
                            return Some(Json::Null);
                        }
                        items.as_array()?;
                        Some(array(items, |item| {
                            fields(item,
                        "id title description reset_type status granted_at expires_at expires_known", &[])
                        }))
                    })],
                ),
                "other_buckets" => scalar(value).or_else(|| strings(value)),
                _ => scalar(value),
            };
            if let Some(value) = public {
                row.set(key, value);
            }
        }
        row
    }
}

#[test]
fn nested_quota_fields_are_projected_at_every_level() {
    let window = view! {label:"5h", duration_mins:300, used:23, resets_at:1900000000};
    let credit = view! {status:"available", balance:"12.50"};
    let item = view! {id:"abc", title:"Reset", description:"Quota", reset_type:"codexRateLimits",
    status:"available", granted_at:1700000000, expires_at:Json::Null, expires_known:false};
    let bank = view! {available_count:1, items:vec![item.clone()]};
    let mut dirty_window = window.clone();
    dirty_window.set("token", "private".into());
    let mut dirty_credit = credit.clone();
    dirty_credit.set("cookie", "private".into());
    let mut dirty_item = item.clone();
    dirty_item.set("unknown", "private".into());
    let dirty_bank = view! {available_count:1, items:vec![dirty_item], refresh_token:"private"};
    let source =
        view! {windows:vec![dirty_window], credit_info:dirty_credit, banked_resets:dirty_bank};
    let row = AccountView::new("test", &source).desktop(false);
    assert_eq!(row.get("windows"), Some(&Json::Array(vec![window])));
    assert_eq!(row.get("credit_info"), Some(&credit));
    assert_eq!(row.get("banked_resets"), Some(&bank));
    let source =
        view! {credit_info:Json::Null, banked_resets:view!{available_count:0, items:Json::Null}};
    let row = AccountView::new("test", &source).desktop(false);
    assert_eq!(row.get("credit_info"), Some(&Json::Null));
    assert_eq!(row.get("banked_resets"), source.get("banked_resets"));
}

pub(crate) struct StatusView<'a, A = &'a [Json]> {
    pub current: Option<&'a str>,
    pub accounts: A,
    pub switching: bool,
    pub settings: &'a Json,
    pub audience: Audience,
}
impl<'a> StatusView<'a> {
    pub fn read(source: &'a Json, audience: Audience) -> Self {
        Self {
            current: source.str_at("current"),
            accounts: source
                .get("accounts")
                .and_then(Json::as_array)
                .unwrap_or_default(),
            switching: source.bool_at("switching").unwrap_or_default(),
            settings: source.get("settings").unwrap_or(&Json::Null),
            audience,
        }
    }

    pub fn setting(&self, key: &str) -> bool {
        self.settings.bool_at(key).unwrap_or_default()
    }
    pub fn rows(&self) -> impl Iterator<Item = AccountView<'a>> {
        self.accounts
            .iter()
            .filter_map(|r| Some(AccountView::new(r.str_at("email")?, r)))
    }
}

impl StatusView<'_, Json> {
    pub(super) fn common(self, resume: Json, providers: Json) -> Json {
        view! {
            accounts: self.accounts, current: self.current.map_or(Json::Null, Json::from),
            switching: self.switching, settings: self.settings.clone(),
            resume: resume, provider_accounts: providers
        }
    }
}
