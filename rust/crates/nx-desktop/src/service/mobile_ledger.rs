//! Mobile projection of the background usage scan. No raw log or account
//! documents are serialized here. Dates in this replica are always UTC+08.
use crate::mobile_http::{hmac, Response};
use crate::relay_client::{encode, entropy};
use nx_providers::{
    official_rates, Currency, Date, PriceRate, PriceTier, Provider, Region, OFFICIAL_PRICE_VERSION,
};
use nx_vault::{account_date, sha256::sha256, Json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

pub(crate) const PATH: &str = "/v2/ledger/query";
pub(crate) const DATASET: &str = "usage-v1";
const ZONE: &str = "Asia/Shanghai";
const BUCKETS: [&str; 8] = [
    "input",
    "cache_read",
    "cache_write",
    "cache_write_5m",
    "cache_write_30m",
    "cache_write_1h",
    "cache_write_12h",
    "output",
];

fn reference(key: &[u8; 32], domain: &str, id: &str) -> String {
    format!(
        "{domain}-{}",
        encode(&hmac(key, format!("{domain}\0{id}").as_bytes())[..16])
    )
}
pub(crate) fn source(key: &[u8; 32]) -> String {
    reference(key, "desk", "")
}

pub(crate) fn account_ref(key: &[u8; 32], row: &Json, email: &str) -> String {
    // A verified Codex subject/workspace fingerprint also occurs in session_meta.
    match row
        .str_at("identity_key")
        .filter(|_| row.bool_at("identity_verified") == Some(true))
    {
        Some(owner) => reference(key, "acct", owner),
        None => reference(key, "acct", &email.to_lowercase()),
    }
}
pub(crate) fn captured(row: &Json) -> i64 {
    row.number_at("fetched_at").unwrap_or_default().max(0.0) as i64
}
pub(crate) fn window_kind(duration: i64) -> &'static str {
    match duration {
        300 => "five_hour",
        10080 => "weekly",
        _ => "other",
    }
}

pub(crate) fn preview(out: &mut Json, raw: &Json, now: u64, id: impl Fn(&str) -> String) {
    let candidate = |field| {
        let email = raw.str_at(field)?;
        if raw.str_at("current") == Some(email) || raw.bool_at("switching") == Some(true) {
            return None;
        }
        let row = raw
            .get("accounts")?
            .as_array()?
            .iter()
            .find(|a| a.str_at("email") == Some(email))?;
        // Bound the preview by both the first reset and fresh_windows' freshness horizon.
        let reset = row
            .get("windows")?
            .as_array()?
            .iter()
            .filter_map(|w| w.number_at("resets_at"))
            .map(|n| n as i64)
            .min()?;
        let expires = reset.min(captured(row).saturating_add(600));
        (expires > now as i64).then_some((email, expires))
    };
    let next = candidate("next");
    let auto = candidate("autoNext");
    let choice = next.or(auto);
    let reason = match choice {
        Some((email, _)) if raw.str_at("pick") == Some(email) => "manual",
        Some(_) => "headroom",
        None => "unavailable",
    };
    out.set(
        "nextId",
        next.map(|(e, _)| id(e)).unwrap_or_default().into(),
    );
    out.set(
        "autoNextId",
        auto.map(|(e, _)| id(e)).unwrap_or_default().into(),
    );
    out.set(
        "recommendation",
        Json::object([
            ("eligible", choice.is_some().into()),
            ("expiresAt", choice.map_or(0, |(_, t)| t).into()),
            ("reasonCode", reason.into()),
        ]),
    );
}

pub(crate) fn providers(key: &[u8; 32], raw: &Json) -> Json {
    let mut rows = raw
        .get("provider_accounts")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .to_vec();
    for (i, row) in rows.iter_mut().enumerate() {
        if let Some(fields) = row.as_object_mut() {
            fields.retain(|(name, _)| {
                matches!(
                    name.as_str(),
                    "id" | "provider"
                        | "region"
                        | "refreshing"
                        | "status"
                        | "retry_at"
                        | "snapshot"
                )
            });
        }
        let id = reference(key, "provider", row.str_at("id").unwrap_or_default());
        row.set("accountRef", id.into());
        row.set("account", format!("账号 {}", i + 1).into());
    }
    rows.into()
}

// A saved desktop summary can contain user-supplied model names. Project
// only typed money, period and coverage values used by the existing card.
pub(crate) fn savings(raw: &Json) -> Json {
    let Some(summary) = raw
        .get("provider_savings")
        .filter(|v| v.bool_at("ok") == Some(true))
    else {
        return Json::Null;
    };
    let mut out = Json::object([("ok", true.into())]);
    for field in ["start", "end"] {
        let Some(day) = summary
            .str_at(field)
            .filter(|v| account_date::valid_date(v))
        else {
            return Json::Null;
        };
        out.set(field, day.into());
    }
    for field in [
        "api_equivalent",
        "paid",
        "allocated_paid",
        "difference",
        "minimum_savings",
    ] {
        if let Some(value) = summary.get(field) {
            if let (Some(currency @ ("USD" | "CNY")), Some(amount)) = (
                value.str_at("currency"),
                value
                    .str_at("amount")
                    .filter(|v| nx_providers::Decimal::parse(v).is_some()),
            ) {
                out.set(
                    field,
                    Json::object([("currency", currency.into()), ("amount", amount.into())]),
                );
            }
        }
    }
    for field in ["priced_tokens", "observed_tokens", "unattributed_tokens"] {
        if let Some(n) = summary.str_at(field).and_then(|s| s.parse::<u128>().ok()) {
            out.set(field, n.to_string().into());
        }
    }
    for field in [
        "unattributed_records",
        "unknown_token_fields",
        "unmatched_records",
    ] {
        if let Some(n) = summary.int_at(field) {
            out.set(field, n.into());
        }
    }
    for field in ["status", "difference_scope"] {
        if let Some(value @ ("partial" | "complete" | "covered" | "unavailable")) =
            summary.str_at(field)
        {
            out.set(field, value.into());
        }
    }
    out
}

#[derive(Clone, Copy, Default)]
pub(in crate::service) struct Details {
    writes: [u128; 5],
    market: Option<&'static str>,
    tariff: Option<&'static str>,
    funding: Option<&'static str>,
    scope: Option<[u8; 32]>,
}
impl Details {
    pub(in crate::service) fn from_raw(raw: &Json, total: u128) -> Self {
        let mut parts = [0; 5];
        for (i, d) in ["5m", "30m", "1h", "12h"].iter().enumerate() {
            parts[i + 1] = raw
                .get("cache_creation")
                .and_then(|v| v.int_at(&format!("ephemeral_{d}_input_tokens")))
                .unwrap_or_default()
                .max(0) as u128;
        }
        if let Some(rest) = total.checked_sub(parts.iter().sum()) {
            parts[0] = rest;
        } else {
            parts = [total, 0, 0, 0, 0];
        }
        let select = |field: &str, choices: &'static [&'static str]| {
            let label = raw.str_at(field)?;
            choices.iter().copied().find(|&choice| choice == label)
        };
        Self {
            writes: parts,
            market: select("price_market", &["cn", "intl"])
                .or_else(|| select("market", &["cn", "intl"])),
            tariff: select(
                "price_tier",
                &[
                    "standard",
                    "standard_up_to_272k",
                    "standard_above_272k",
                    "peak",
                    "off_peak",
                ],
            )
            .or_else(|| {
                select(
                    "tier",
                    &[
                        "standard",
                        "standard_up_to_272k",
                        "standard_above_272k",
                        "peak",
                        "off_peak",
                    ],
                )
            }),
            funding: select("funding", &["subscription", "api", "overage"]),
            scope: raw
                .str_at("scope_id")
                .filter(|s| !s.is_empty())
                .map(|s| sha256(s.as_bytes())),
        }
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Group {
    day: String,
    tool: &'static str,
    owner: Option<String>,
    model: String,
    market: Option<&'static str>,
    tariff: Option<&'static str>,
    funding: &'static str,
    scope: Option<[u8; 32]>,
    // Index of the unique official rate identified at request time.
    rate: Option<usize>,
}

#[derive(Default)]
pub struct Usage {
    pub(super) captured: i64,
    pub(super) missing: BTreeSet<String>,
    groups: BTreeMap<Group, [u128; 8]>,
}

fn date(d: Date) -> String {
    let (y, m, d) = d.year_month_day();
    format!("{y:04}-{m:02}-{d:02}")
}
fn tier(t: PriceTier) -> &'static str {
    match t {
        PriceTier::Standard => "standard",
        PriceTier::StandardUpTo272k => "standard_up_to_272k",
        PriceTier::StandardAbove272k => "standard_above_272k",
        PriceTier::Peak => "peak",
        PriceTier::OffPeak => "off_peak",
    }
}

impl Usage {
    // Both log adapters include cache creation in input. Split it exactly once.
    pub(in crate::service) fn record(
        &mut self,
        agent: &str,
        seconds: Option<i64>,
        owner: Option<&str>,
        model: &str,
        input: u128,
        cached: u128,
        output: u128,
        details: Details,
    ) {
        let Some(seconds) = seconds.filter(|s| (946656000..4102416000).contains(s)) else {
            return;
        };
        let day = account_date::day(seconds + 28800);
        let tool = match agent {
            "codex" => "Codex",
            "claude" => "Claude",
            "dsh" => "DSH",
            "gemini" => "Gemini",
            "antigravity" => "Antigravity",
            "opencode" => "OpenCode",
            "zcode" => "ZCode",
            "copilot" => "Copilot",
            _ => return,
        };
        let market = |r: &PriceRate| {
            if r.market == Region::China {
                "cn"
            } else {
                "intl"
            }
        };
        let mut candidates = official_rates().iter().enumerate().filter(|(_, r)| {
            r.model == model
                && date(r.effective_from) <= day
                && r.effective_until.is_none_or(|until| day < date(until))
                && details.market.is_none_or(|v| v == market(r))
                && match details.tariff {
                    Some(explicit) => explicit == tier(r.tier),
                    None => match r.tier {
                        PriceTier::StandardUpTo272k => input + cached <= 272000,
                        PriceTier::StandardAbove272k => input + cached > 272000,
                        _ => true,
                    },
                }
        });
        // Don't infer a billing market or peak tariff from the PC's time zone.
        let rate = candidates
            .next()
            .map(|(i, _)| i)
            .filter(|_| candidates.next().is_none());
        let group = Group {
            day,
            tool,
            owner: owner.map(str::to_owned),
            model: model.to_owned(),
            market: rate
                .map(|i| market(&official_rates()[i]))
                .or(details.market),
            tariff: rate
                .map(|i| tier(official_rates()[i].tier))
                .or(details.tariff),
            funding: details.funding.unwrap_or("unknown"),
            scope: details.scope,
            rate,
        };
        let totals = self.groups.entry(group).or_default();
        let [write, m5, m30, h1, h12] = details.writes;
        let fresh = input - details.writes.iter().sum::<u128>();
        for (dest, n) in totals
            .iter_mut()
            .zip([fresh, cached, write, m5, m30, h1, h12, output])
        {
            *dest += n;
        }
    }
}

fn decimal(value: u128, places: usize) -> String {
    let scale = 10u128.pow(places as u32);
    format!("{}.{:0places$}", value / scale, value % scale)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

// Prices are represented in 10^-12 units by nx-providers. M2 verifies
// perMillion at 8 places and equivalent at 14 places, entirely as integers.
fn prices(r: &PriceRate) -> [Option<u128>; 8] {
    let p = r.per_million;
    [
        p.input,
        p.cache_read,
        p.cache_write,
        p.cache_write_5m,
        p.cache_write_30m,
        p.cache_write_1h,
        p.cache_write_12h,
        p.output,
    ]
    .map(|v| v.map(|x| (x.0 / 10000) as u128))
}

fn dimensions(r: &PriceRate) -> Json {
    let vendor = match r.provider {
        Provider::OpenAi => "openai",
        Provider::Anthropic => "anthropic",
        Provider::Google => "google",
        Provider::DeepSeek => "deepseek",
        Provider::Moonshot => "moonshot",
        Provider::Zhipu => "zhipu",
        Provider::GitHub => "github",
    };
    Json::object([
        ("vendor", vendor.into()),
        ("model", r.model.into()),
        (
            "market",
            if r.market == Region::China {
                "cn"
            } else {
                "intl"
            }
            .into(),
        ),
        ("tier", tier(r.tier).into()),
        (
            "currency",
            if r.currency == Currency::Usd {
                "USD"
            } else {
                "CNY"
            }
            .into(),
        ),
    ])
}
fn rates(r: &PriceRate) -> Vec<Json> {
    let mut result = Vec::new();
    for (bucket, price) in BUCKETS.into_iter().zip(prices(r)) {
        let Some(price) = price else { continue };
        let mut rate = dimensions(r);
        rate.set("bucket", bucket.into());
        rate.set("validDay", date(r.effective_from).into());
        rate.set("untilExcl", r.effective_until.map(date).into());
        rate.set("perMillion", decimal(price, 8).into());
        rate.set("version", OFFICIAL_PRICE_VERSION.into());
        rate.set("source", r.source.split('#').next().unwrap().into());
        result.push(rate);
    }
    result
}

impl Group {
    fn project(&self, key: &[u8; 32], counts: &[u128; 8]) -> Result<(String, Json), u16> {
        let matched = self.rate.map(|i| &official_rates()[i]);
        let known = official_rates().iter().find(|r| r.model == self.model);
        let mut row = if let Some(r) = matched {
            dimensions(r)
        } else {
            let mut obj = Json::object(
                ["vendor", "model", "market", "tier", "currency"].map(|k| (k, Json::Null)),
            );
            if let Some(r) = known {
                obj.set("model", r.model.into());
                obj.set("vendor", dimensions(r).remove("vendor").unwrap());
            }
            obj.set("market", self.market.map_or(Json::Null, Json::from));
            obj.set("tier", self.tariff.map_or(Json::Null, Json::from));
            obj
        };
        let owner = self.owner.as_deref();
        let account = owner.map(|id| reference(key, "acct", id));
        let scope = self
            .scope
            .map(|digest| reference(key, "scope", &encode(&digest)))
            .or_else(|| owner.map(|id| reference(key, "scope", id)));
        row.set("day", self.day.clone().into());
        row.set("tool", self.tool.into());
        row.set("accountRef", account.into());
        row.set("scopeRef", scope.into());
        row.set("funding", self.funding.into());
        // No untrusted model text on the wire, even for unknown models.
        let id = reference(
            key,
            "row",
            &format!("{}\0{}", row.to_compact().map_err(|_| 503u16)?, self.model),
        );
        row.set("rowKey", id.clone().into());
        let mut priced = 0;
        let mut amount = 0u128;
        if let Some(r) = matched {
            for (n, p) in counts.iter().zip(prices(r)) {
                if let Some(p) = p {
                    priced += n;
                    amount = amount
                        .checked_add(n.checked_mul(p).ok_or(503u16)?)
                        .ok_or(503u16)?;
                }
            }
        }
        let observed = counts.iter().sum::<u128>();
        if amount >= 10u128.pow(34) || observed >= 10u128.pow(36) {
            return Err(503);
        }
        row.set(
            "tokens",
            Json::object(
                BUCKETS
                    .into_iter()
                    .zip(counts.iter().map(|n| n.to_string().into())),
            ),
        );
        row.set("observed", observed.to_string().into());
        row.set("priced", priced.to_string().into());
        row.set(
            "equivalent",
            (priced > 0).then(|| decimal(amount, 14)).into(),
        );
        row.set(
            "priceVersion",
            matched.map_or(Json::Null, |_| OFFICIAL_PRICE_VERSION.into()),
        );
        row.set(
            "coverage",
            if priced == observed {
                "complete"
            } else if priced == 0 {
                "unpriced"
            } else {
                "partial"
            }
            .into(),
        );
        row.set(
            "reason",
            if priced == observed {
                Json::Null
            } else if known.is_none() {
                "unknown-model".into()
            } else if matched.is_none() {
                "no-unique-rate".into()
            } else {
                "unpriced-bucket".into()
            },
        );
        Ok((id, row))
    }
}

// Keep immutable encoded pages and row fingerprints, not copies of the scan.
// Cursors die on restart, eviction, expiry or a change of grant/range.
const PAGE_BYTES: usize = 30 * 1024;
const MAX_PAGES: usize = 128;
#[derive(Default)]
pub(crate) struct History(VecDeque<Batch>);
struct Batch {
    scope: String,
    base: Option<String>,
    limit: usize,
    created: u64,
    cursor: String,
    hashes: BTreeMap<String, [u8; 32]>,
    pages: Vec<(String, Vec<u8>)>,
}
#[derive(Default)]
struct Page {
    rows: Vec<Json>,
    removed: Vec<Json>,
    rates: Vec<Json>,
    missing: Vec<Json>,
    size: usize,
}
fn token() -> Result<String, u16> {
    Ok(encode(&entropy::<16>().map_err(|_| 503u16)?))
}
fn optional(q: &Json, name: &str) -> Result<Option<String>, u16> {
    match q.get(name) {
        Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) if !s.is_empty() && s.len() <= 1024 => Ok(Some(s.clone())),
        _ => Err(400),
    }
}
impl History {
    pub(crate) fn query(
        &mut self,
        key: &[u8; 32],
        grant: &str,
        q: &Json,
        now: u64,
        read: impl FnOnce() -> Option<Arc<Usage>>,
    ) -> Response {
        match self.fetch(key, grant, q, now, read) {
            Ok(bytes) => {
                let mut response = Response::error(200);
                response.body = bytes.to_vec();
                response
            }
            Err(409) => Response::json(409, Json::object([("error", "cursor_expired".into())])),
            Err(code) => Response::error(code),
        }
    }
    fn fetch(
        &mut self,
        key: &[u8; 32],
        grant: &str,
        q: &Json,
        now: u64,
        read: impl FnOnce() -> Option<Arc<Usage>>,
    ) -> Result<&[u8], u16> {
        if q.int_at("schema") != Some(1)
            || q.str_at("zone") != Some(ZONE)
            || q.as_object().is_none_or(|v| v.len() != 7)
        {
            return Err(400);
        }
        let day = |field| {
            q.str_at(field)
                .filter(|s| s.starts_with("20") && account_date::valid_date(s))
                .ok_or(400u16)
        };
        let (start, end) = (day("start")?, day("endExcl")?);
        if start >= end {
            return Err(400);
        }
        let limit = q
            .int_at("limit")
            .filter(|v| (1..=100).contains(v))
            .ok_or(400u16)? as usize;
        let cursor = optional(q, "cursor")?;
        let page = optional(q, "page")?;
        let source = source(key);
        let scope = format!("{source}:{DATASET}:{grant}:{ZONE}:{start}:{end}");
        self.0.retain(|b| now.saturating_sub(b.created) < 1800);
        if let Some(page) = page {
            return self
                .0
                .iter()
                .filter(|b| b.scope == scope && b.base == cursor && b.limit == limit)
                .flat_map(|b| &b.pages)
                .find(|(id, _)| *id == page)
                .map(|(_, body)| body.as_slice())
                .ok_or(409);
        }
        let previous = cursor
            .as_ref()
            .map(|c| {
                self.0
                    .iter()
                    .find(|b| b.scope == scope && b.cursor == *c)
                    .ok_or(409u16)
            })
            .transpose()?;
        let usage = read().ok_or(503u16)?;
        let as_of = if usage.captured > 0 {
            usage.captured * 1000
        } else {
            now as i64 * 1000
        };
        let snapshot = token()?;
        let mut batch = Batch {
            scope,
            base: cursor,
            limit,
            created: now,
            cursor: token()?,
            hashes: BTreeMap::new(),
            pages: vec![],
        };
        let mut pages = vec![Page::default()];
        let mut add = |kind: &str, value: Json| -> Result<(), u16> {
            let n = value.to_bytes().map_err(|_| 503u16)?.len() + 1;
            let p = pages.last().unwrap();
            // Reserve space for the fixed schema, range, references and page tokens.
            if p.size + n > PAGE_BYTES - 1024 || (kind == "rows" && p.rows.len() == limit) {
                if pages.len() == MAX_PAGES {
                    return Err(413);
                }
                pages.push(Page::default());
            }
            let p = pages.last_mut().unwrap();
            p.size += n;
            match kind {
                "rows" => p.rows.push(value),
                "rates" => p.rates.push(value),
                "missingDays" => p.missing.push(value),
                _ => p.removed.push(value),
            }
            Ok(())
        };
        // All official rates are immutable within a process. Version changes
        // invalidate the in-memory cursors and therefore force a fresh table.
        if previous.is_none() {
            for rate in official_rates().iter().filter(|r| {
                date(r.effective_from).as_str() < end
                    && r.effective_until.is_none_or(|d| date(d).as_str() > start)
            }) {
                for item in rates(rate) {
                    add("rates", item)?;
                }
            }
        }
        for gap in &usage.missing {
            if gap.as_str() >= start && gap.as_str() < end {
                add("missingDays", gap.into())?;
            }
        }
        for (group, counts) in &usage.groups {
            if group.day.as_str() < start || group.day.as_str() >= end {
                continue;
            }
            let (id, mut row) = group.project(key, counts)?;
            let hash = sha256(&row.to_bytes().map_err(|_| 503u16)?);
            let changed = previous.and_then(|b| b.hashes.get(&id)) != Some(&hash);
            batch.hashes.insert(id, hash);
            if changed {
                row.set("rev", as_of.into());
                add("rows", row)?;
            }
        }
        if let Some(previous) = previous {
            for id in previous
                .hashes
                .keys()
                .filter(|id| !batch.hashes.contains_key(*id))
            {
                add("removedKeys", id.into())?;
            }
        }
        let count = pages.len();
        let mut current = String::new();
        for (i, p) in pages.into_iter().enumerate() {
            let last = i + 1 == count;
            let next = if last { None } else { Some(token()?) };
            let body = Json::object([
                ("schema", 1.into()),
                ("sourceRef", source.as_str().into()),
                ("dataset", DATASET.into()),
                ("snapshot", snapshot.as_str().into()),
                ("start", start.into()),
                ("endExcl", end.into()),
                ("zone", ZONE.into()),
                (
                    "mode",
                    if previous.is_some() { "delta" } else { "full" }.into(),
                ),
                ("asOfMs", as_of.into()),
                ("nextPage", next.clone().into()),
                ("cursor", last.then(|| batch.cursor.clone()).into()),
                ("rows", p.rows.into()),
                ("removedKeys", p.removed.into()),
                ("rates", p.rates.into()),
                ("missingDays", p.missing.into()),
            ])
            .to_bytes()
            .map_err(|_| 503u16)?;
            if body.len() > PAGE_BYTES {
                return Err(413);
            }
            batch.pages.push((current, body));
            current = next.unwrap_or_default();
        }
        self.0.truncate(7);
        self.0.push_front(batch);
        Ok(&self.0[0].pages[0].1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobile_http::{snapshot, Mobile};
    const NOW: i64 = 1798042200;
    const KEY: [u8; 32] = [13; 32];
    fn query(limit: i64) -> Json {
        Json::object([
            ("schema", 1.into()),
            ("start", "2026-12-01".into()),
            ("endExcl", "2027-01-01".into()),
            ("zone", ZONE.into()),
            ("cursor", Json::Null),
            ("page", Json::Null),
            ("limit", limit.into()),
        ])
    }
    fn sample() -> Usage {
        let mut scan = Usage {
            captured: NOW,
            ..Usage::default()
        };
        let writes=Details::from_raw(&Json::parse(r#"{"cache_creation":{"ephemeral_5m_input_tokens":4,"ephemeral_30m_input_tokens":5,"ephemeral_1h_input_tokens":6,"ephemeral_12h_input_tokens":7}}"#).unwrap(),25);
        scan.record(
            "claude",
            Some(NOW),
            Some("first@example.invalid"),
            "claude-opus-5-6",
            26,
            2,
            8,
            writes,
        );
        scan.record(
            "codex",
            Some(NOW),
            Some("subject"),
            "gpt-6.3-astra",
            100,
            10,
            2,
            Details::default(),
        );
        scan.record(
            "codex",
            Some(NOW),
            None,
            "sk-private-prompt",
            100,
            10,
            2,
            Details::default(),
        );
        scan
    }
    fn fetch(history: &mut History, q: &Json, scan: Option<Usage>) -> Json {
        let response = history.query(&KEY, "phone", q, NOW as u64, || scan.map(Arc::new));
        assert_eq!(response.code, 200);
        assert!(response.body.len() <= PAGE_BYTES);
        let text = String::from_utf8(response.body).unwrap();
        assert!(!text.contains('@') && !text.contains("sk-private") && !text.contains("subject"));
        Json::parse(&text).unwrap()
    }
    fn list<'a>(doc: &'a Json, name: &str) -> &'a [Json] {
        doc.get(name).unwrap().as_array().unwrap()
    }
    fn status() -> Json {
        let raw=Json::parse(r#"{
            "accounts":[{"email":"first@example.invalid","alias":"Cookie=secret","identity_key":"subject","identity_verified":true},
                {"email":"second@example.invalid","alias":"D:\\secret","plan":"pro","fetched_at":1798042190.5,
                "windows":[{"duration_mins":300,"used":42,"resets_at":1798043900}]}],
            "provider_accounts":[{"provider":"deepseek","account":"secret@example.invalid"}],
            "current":"first@example.invalid","next":"second@example.invalid","autoNext":"second@example.invalid"
        }"#).unwrap();
        let mut m = Mobile::new(KEY);
        let status = snapshot(&mut m, &raw, NOW as u64);
        assert_eq!(
            status.int_at("revision"),
            snapshot(&mut m, &raw, NOW as u64 + 1).int_at("revision")
        );
        assert_eq!(
            snapshot(&mut m, &raw, NOW as u64 + 601).str_at("nextId"),
            Some("")
        );
        status
    }
    #[test]
    fn preview_uses_desktop_policy_and_exclusions() {
        let mut service = super::super::Service::new();
        let now = service.ports.clock.now_unix();
        let candidate = |email: &str, locked: bool| {
            Json::object([
                ("email", email.into()),
                ("ok", true.into()),
                ("plan", "pro".into()),
                ("identity_verified", true.into()),
                ("locked", locked.into()),
                ("fetched_at", now.into()),
                (
                    "windows",
                    Json::Array(
                        [300, 10080]
                            .map(|mins| {
                                Json::object([
                                    ("duration_mins", mins.into()),
                                    ("used", 10.into()),
                                    ("resets_at", (now + 3600).into()),
                                ])
                            })
                            .into(),
                    ),
                ),
            ])
        };
        let accounts = Json::Array(vec![
            candidate("first", false),
            candidate("locked", true),
            candidate("next", false),
        ]);
        let roster = Some((accounts, Some("first".to_owned())));
        let view = service.relay_projection(roster.clone(), false);
        assert_eq!(view.recommended.as_str(), Some("next"));
        assert_eq!(view.automatic, view.recommended);
        service
            .settings
            .set("auto_relay_excluded", Json::Array(vec!["next".into()]));
        let view = service.relay_projection(roster, false);
        assert!(view.recommended.is_null() && view.automatic.is_null());
        assert!(!service.switching);
    }

    #[test]
    fn projection_and_m2_fixture() {
        let status = status();
        let accounts = list(&status, "accounts");
        assert_eq!(status.str_at("nextId"), accounts[1].str_at("id"));
        assert_eq!(status.str_at("autoNextId"), accounts[1].str_at("id"));
        assert_eq!(
            status.get("recommendation").unwrap().int_at("expiresAt"),
            Some(NOW + 590)
        );
        assert_eq!(
            status.get("recommendation").unwrap().bool_at("eligible"),
            Some(true)
        );
        let w = &list(&accounts[1], "windows")[0];
        assert_eq!(w.int_at("capturedAt"), Some(NOW - 10));
        assert_eq!(w.str_at("windowKind"), Some("five_hour"));
        assert!(!status.to_compact().unwrap().contains("secret"));
        let mut history = History::default();
        let mut q = query(1);
        let mut pages = vec![fetch(&mut history, &q, Some(sample()))];
        while let Some(next) = pages.last().unwrap().str_at("nextPage") {
            q.set("page", next.into());
            let page = fetch(&mut history, &q, None);
            assert_eq!(pages[0].str_at("snapshot"), page.str_at("snapshot"));
            assert_eq!(pages[0].int_at("asOfMs"), page.int_at("asOfMs"));
            pages.push(page);
        }
        assert_eq!(pages.len(), 3);
        let row = &list(&pages[0], "rows")[0];
        assert_eq!(row.str_at("day"), Some("2026-12-24"));
        assert_eq!(row.str_at("observed"), Some("36"));
        assert_eq!(row.str_at("priced"), Some("21"));
        assert_eq!(row.str_at("equivalent"), Some("0.0002324"));
        assert_eq!(row.str_at("coverage"), Some("partial"));
        for (i, bucket) in BUCKETS.iter().enumerate() {
            assert_eq!(
                row.get("tokens").unwrap().str_at(bucket),
                Some((i + 1).to_string().as_str())
            );
        }
        let rows: Vec<_> = pages.iter().flat_map(|p| list(p, "rows")).collect();
        let gpt = rows
            .iter()
            .find(|r| r.str_at("model") == Some("gpt-6.3-astra"))
            .unwrap();
        assert_eq!(gpt.str_at("coverage"), Some("complete"));
        assert_eq!(gpt.str_at("accountRef"), accounts[0].str_at("accountRef"));
        for (data,fields) in [
            (&pages[0],"schema sourceRef dataset snapshot start endExcl zone mode asOfMs nextPage cursor rows removedKeys rates missingDays"),
            (row,"rowKey rev day tool accountRef scopeRef funding vendor model market tier currency tokens observed priced equivalent priceVersion coverage reason"),
            (&list(&pages[0],"rates")[0],"vendor model market tier currency bucket validDay untilExcl perMillion version source"),
        ]{
            assert_eq!(data.as_object().unwrap().len(),fields.split_whitespace().count());
            for key in fields.split_whitespace(){assert!(data.contains_key(key),"{key}");}
        }
        // Optional checkout of the real Harmony repository, including its in-memory SQL harness.
        if let Some(root) = std::env::var_os("NX_M2_ROOT") {
            use std::{
                io::Write,
                process::{Command, Stdio},
            };
            let mut node = Command::new("node")
                .current_dir(root)
                .args(["-e", include_str!("../../tests/mobile_ledger_m2.cjs")])
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            node.stdin
                .take()
                .unwrap()
                .write_all(
                    &Json::object([("status", status), ("pages", pages.into())])
                        .to_bytes()
                        .unwrap(),
                )
                .unwrap();
            assert!(node.wait().unwrap().success());
        }
    }
    #[test]
    fn cursor_scope_delta_replacement_deletion_and_expiry() {
        let mut history = History::default();
        let mut q = query(100);
        let first = fetch(&mut history, &q, Some(sample()));
        q.set("cursor", first.get("cursor").unwrap().clone());
        for (grant, now) in [("other", NOW), ("phone", NOW + 1)] {
            let mut different = q.clone();
            if grant == "phone" {
                different.set("start", "2026-12-02".into());
            }
            assert_eq!(
                history
                    .query(&KEY, grant, &different, now as u64, || None)
                    .code,
                409
            );
        }
        let same = fetch(&mut history, &q, Some(sample()));
        for k in ["rows", "rates", "removedKeys"] {
            assert!(list(&same, k).is_empty());
        }
        let mut changed = Usage {
            captured: NOW + 1,
            ..Usage::default()
        };
        changed.record(
            "codex",
            Some(NOW),
            Some("subject"),
            "gpt-6.3-astra",
            101,
            10,
            2,
            Details::default(),
        );
        let delta = fetch(&mut history, &q, Some(changed));
        assert_eq!(delta.str_at("mode"), Some("delta"));
        assert_eq!(list(&delta, "removedKeys").len(), 2);
        assert_eq!(list(&delta, "rows").len(), 1);
        assert_eq!(list(&delta, "rows")[0].str_at("observed"), Some("113"));
        assert_eq!(
            history
                .query(&KEY, "phone", &q, NOW as u64 + 1800, || None)
                .code,
            409
        );
    }
    #[test]
    fn byte_limit_and_invalid_requests() {
        let mut scan = sample();
        for i in 0..95 {
            scan.record(
                "codex",
                Some(NOW),
                Some(&format!("acct{i}")),
                "gpt-6.3-astra",
                1,
                2,
                3,
                Details::default(),
            );
        }
        let mut h = History::default();
        let mut q = query(100);
        assert_eq!(h.query(&KEY, "phone", &q, NOW as u64, || None).code, 503);
        let first = fetch(&mut h, &q, Some(scan));
        assert!(list(&first, "rows").len() < 98);
        q.set("page", first.str_at("nextPage").unwrap().into());
        assert_eq!(h.query(&KEY, "other", &q, NOW as u64, || None).code, 409);
        for limit in [0, 101] {
            assert_eq!(
                h.query(&KEY, "phone", &query(limit), NOW as u64, || None)
                    .code,
                400
            );
        }
    }
}
