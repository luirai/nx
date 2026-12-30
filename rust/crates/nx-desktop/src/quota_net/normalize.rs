use super::*;

fn safe_reason(value: Option<&Json>) -> Option<String> {
    let text = value?.as_str()?.trim().to_lowercase();
    let mut output = String::new();
    for ch in text.chars().take(64) {
        if ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':' | '-') {
            output.push(ch);
        } else {
            output.push('_');
        }
    }
    let cleaned = output
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn rejection_reason(rate: &Json) -> Option<String> {
    for key in [
        "reason",
        "rejection_reason",
        "blocked_reason",
        "limit_reason",
    ] {
        if let Some(text) = safe_reason(rate.get(key)) {
            return Some(text);
        }
    }
    None
}

fn availability(rate: &Json) -> (Json, Json, Json) {
    let allowed = rate.bool_at("allowed").map_or(Json::Null, Json::Bool);
    let reached = rate.bool_at("limit_reached").map_or(Json::Null, Json::Bool);
    let reason = rejection_reason(rate).map_or(Json::Null, Json::from);
    (allowed, reached, reason)
}

pub(super) fn rate_limit(raw: &Json) -> Result<&Json, Failure> {
    raw.get("rate_limit")
        .filter(|v| v.as_object().is_some())
        .ok_or_else(|| Failure::code_str("schema").with_phase("quota"))
}

fn numeric(value: Option<&Json>, minimum: f64, maximum: Option<f64>) -> Option<f64> {
    let number = value?.as_number()?;
    if !number.is_finite() || number < minimum {
        return None;
    }
    if maximum.is_some_and(|limit| number > limit) {
        return None;
    }
    Some(number)
}

fn duration_label(minutes: f64) -> String {
    if (minutes - 300.0).abs() < f64::EPSILON {
        "5h".to_owned()
    } else if (minutes - 10_080.0).abs() < f64::EPSILON {
        "周".to_owned()
    } else if minutes != 0.0 && (minutes % 1440.0).abs() < f64::EPSILON {
        format!("{}d", (minutes / 1440.0) as i64)
    } else if minutes != 0.0 && (minutes % 60.0).abs() < f64::EPSILON {
        format!("{}h", (minutes / 60.0) as i64)
    } else if minutes != 0.0 {
        format!("{}m", minutes as i64)
    } else {
        "?".to_owned()
    }
}

fn normalize_usage_credits(raw: &Json) -> Json {
    let empty = |status: &str| view! {status: status, balance: Json::Null};
    if raw.as_object().is_none() {
        return empty("invalid");
    }
    if raw.bool_at("unlimited") == Some(true) {
        return empty("unlimited");
    }
    let text = match raw.get("balance") {
        None | Some(Json::Null) => return empty("not_provided"),
        Some(Json::Str(s)) => s.trim().to_owned(),
        Some(Json::Int(n)) => n.to_string(),
        Some(Json::Float(n)) if n.is_finite() => n.to_string(),
        _ => return empty("invalid"),
    };
    let Some(n) = text
        .parse::<f64>()
        .ok()
        .filter(|n| text.len() <= 80 && n.is_finite() && *n >= 0.0)
    else {
        return empty("invalid");
    };
    let balance = if text.contains(['e', 'E']) {
        format!("{n:.12}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    } else {
        text
    };
    view! {status: "available", balance: balance}
}

pub(super) fn banked_resets(raw: &Json) -> Json {
    let Some(count) = raw.int_at("available_count").filter(|n| *n >= 0) else {
        return Json::Null;
    };

    let project = |r: &Json| {
        let label = |key: &str, limit| {
            r.str_at(key)
                .map(|v| v.chars().take(limit).collect::<String>())
        };
        let reset_type = match r.str_at("reset_type") {
            Some("codex" | "codex_rate_limits" | "codexRateLimits") => "codexRateLimits",
            _ => "unknown",
        };
        let status = r
            .str_at("status")
            .filter(|s| matches!(*s, "available" | "redeeming" | "redeemed"))
            .unwrap_or("unknown");
        let id = r
            .str_at("id")
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .map_or(Json::Null, Json::from);
        view! {
            id: id, title: label("title", 100), description: label("description", 300),
            reset_type: reset_type, status: status,
            granted_at: optional_number(r.get("granted_at").and_then(timestamp_value)),
            expires_at: optional_number(r.get("expires_at").and_then(timestamp_value)),
            expires_known: r.contains_key("expires_at")
        }
    };
    let items = raw
        .get("credits")
        .and_then(Json::as_array)
        .map_or(Json::Null, |rows| {
            Json::Array(
                rows.iter()
                    .filter(|r| r.as_object().is_some())
                    .take(50)
                    .map(project)
                    .collect(),
            )
        });
    view! {available_count: count, items: items}
}

fn timestamp_value(value: &Json) -> Option<f64> {
    let number = value.as_number()?;
    if number.is_finite() && number > 0.0 && number <= 253_402_300_799.0 {
        Some(number)
    } else {
        None
    }
}

// Project from the HTTP schema directly. The primary endpoint provides
// only the reset count, the optional detail request supplies the items.
pub(super) fn normalize_limits(raw: &Json, email: &str, fetched_at: i64) -> Result<Json, Failure> {
    let schema = || Failure::code_str("schema").with_phase("quota");
    let rate = rate_limit(raw)?;
    let mut windows = Vec::new();
    for w in ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|k| rate.get(k))
        .filter(|w| !w.is_null())
    {
        let used = numeric(w.get("used_percent"), 0.0, Some(100.0)).ok_or_else(schema)?;
        let duration = w
            .number_at("limit_window_seconds")
            .map(|s| s / 60.0)
            .filter(|d| d.is_finite() && *d >= 1.0)
            .ok_or_else(schema)?;
        let reset = numeric(w.get("reset_at"), 1.0, None)
            .filter(|n| *n < 253402300800.0)
            .ok_or_else(schema)?;
        windows.push(view! {
            label: duration_label(duration), duration_mins: number_json(duration),
            used: number_json(used), resets_at: number_json(reset)
        });
    }
    if windows.is_empty() {
        return Err(schema());
    }
    let credits = raw.get("credits").unwrap_or(&Json::Null);
    let credit = normalize_usage_credits(credits);
    let (allowed, reached, reason) = availability(rate);
    let resets = raw
        .get("rate_limit_reset_credits")
        .and_then(|v| v.int_at("available_count"))
        .filter(|n| *n >= 0)
        .map_or(
            Json::Null,
            |count| view! {available_count: count, items: Json::Null},
        );
    Ok(view! {
        email: email, ok: true, err: Json::Null, error_code: Json::Null,
        plan: raw.str_at("plan_type").filter(|p|!p.is_empty()).unwrap_or("unknown"),
        windows: windows, credits: credit.get("balance").cloned().unwrap_or(Json::Null),
        credit_info: credit, credits_declared: credits.bool_at("has_credits").map_or(Json::Null,Json::Bool),
        allowed: allowed, limit_reached: reached, reject_reason: reason, banked_resets: resets,
        bucket: "codex", other_buckets: Vec::<Json>::new(), fetched_at: fetched_at
    })
}

pub fn quota_snapshot(result: &Json) -> Option<nx_vault::quota::QuotaSnapshot> {
    nx_vault::quota::AccountQuota::from_json(result)
        .map(|account| nx_vault::quota::normalize_quota(&account))
}

fn usage_count(value: Option<&Json>) -> Option<i64> {
    match value? {
        Json::Int(number) if *number >= 0 => Some(*number),
        Json::Str(text) if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) => {
            text.parse::<i64>().ok().filter(|number| *number >= 0)
        }
        _ => None,
    }
}

fn usage_wire(value: Option<i64>) -> Json {
    match value {
        None => Json::Null,
        Some(number) if number > 9_007_199_254_740_991 => Json::from(number.to_string()),
        Some(number) => Json::Int(number),
    }
}

fn valid_iso_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let year = text[0..4].parse::<u32>();
    let month = text[5..7].parse::<u32>();
    let day = text[8..10].parse::<u32>();
    let (Ok(year), Ok(month), Ok(day)) = (year, month, day) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    day <= max_day
}

pub(crate) const USAGE_COUNTERS: [(&str, &str); 5] = [
    ("lifetimeTokens", "lifetime_tokens"),
    ("peakDailyTokens", "peak_daily_tokens"),
    ("longestRunningTurnSec", "longest_running_turn_sec"),
    ("currentStreakDays", "current_streak_days"),
    ("longestStreakDays", "longest_streak_days"),
];
pub(super) fn normalize_usage(raw: &Json, fetched_at: i64) -> Result<Json, Failure> {
    let stats = raw
        .get("stats")
        .filter(|v| {
            v.as_object().is_some()
                && !raw
                    .get_path(&["metadata", "stats_error"])
                    .is_some_and(Json::truthy)
        })
        .ok_or_else(|| Failure::code_str("schema").with_phase("usage"))?;
    let clean_summary = Json::object(
        USAGE_COUNTERS.map(|(name, key)| (name, usage_wire(usage_count(stats.get(key))))),
    );
    let mut buckets = Json::Null;
    let mut conflicts: BTreeSet<String> = BTreeSet::new();
    if let Some(raw) = stats.get("daily_usage_buckets").and_then(Json::as_array) {
        let mut days: BTreeMap<String, i64> = BTreeMap::new();

        for item in raw {
            let Some(day) = item.str_at("start_date") else {
                continue;
            };
            if !valid_iso_date(day) {
                continue;
            }
            let Some(tokens) = usage_count(item.get("tokens")) else {
                continue;
            };

            if days
                .insert(day.to_owned(), tokens)
                .is_some_and(|n| n != tokens)
            {
                conflicts.insert(day.to_owned());
            }
        }
        let rows = days
            .into_iter()
            .filter(|(day, _)| !conflicts.contains(day))
            .map(|(day, tokens)| {
                Json::object([
                    ("startDate", Json::from(day)),
                    ("tokens", usage_wire(Some(tokens))),
                ])
            })
            .collect();
        buckets = Json::Array(rows);
    }

    Ok(view! {
        ok: true, source: "account/usage/read", scope: "chatgpt_account_activity",
        fetched_at: fetched_at, summary: clean_summary, dailyUsageBuckets: buckets,
        conflicting_dates: Json::Array(conflicts.into_iter().map(Json::from).collect())
    })
}

pub(super) fn subscription_from_credential(document: &Json, email: &str) -> Json {
    let payload = crate::vault_store::token_claims(document);
    let until = payload
        .get_path(&[
            "https://api.openai.com/auth",
            "chatgpt_subscription_active_until",
        ])
        .and_then(timestamp_value);

    let (status, kind, source) = if until.is_some() {
        ("cached_hint", "entitlement_hint", "credential_claim")
    } else {
        ("not_provided", "not_available", "not_available")
    };
    view! {
        ok: true, status: status, date: optional_number(until), date_kind: kind, source: source,
        verified: false, observed_at: Json::Null, checked_at: Json::Null,
        account_read_ok: false, account_checked_online: false, error: Json::Null,
        billing_date_supported: false, identity_key: Json::Null, email: email
    }
}

#[test]
fn single_window_allows_null_but_rejects_broken_secondary() {
    for (secondary, valid) in [("null", true), ("{}", false), ("42", false)] {
        let body=r#"{"rate_limit":{"primary_window":{"used_percent":25,"limit_window_seconds":18000,"reset_at":1900000000},"secondary_window":SECONDARY},"plan_type":"plus"}"#.replace("SECONDARY",secondary);
        let raw = Json::parse_bytes(body.as_bytes()).unwrap();
        assert_eq!(
            normalize_limits(&raw, "a@example.com", 1800000000).is_ok(),
            valid
        );
    }
}
