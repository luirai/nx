//! Read only account metadata and usage counters. Never infer an event owner
//! from the account that happens to be signed in at scan time.
use super::*;
type Labels = BTreeMap<String, (String, String)>;
// Keep dated device totals separate from explicitly attributed accounts. Re-reading a period never adds
// the same day twice. Missing logs do not erase previously recorded days.
pub(super) fn remember(data: &Path, report: &mut Json, start: &str, end: &str) {
    let path = data.join("agent-history.json");
    let mut saved = if path.exists() {
        let Some(s) = source(path.clone()) else {
            return;
        };
        s
    } else {
        Json::Object(vec![])
    };
    let original = saved.clone();
    let Some(rows) = report.get_mut("rows").and_then(Json::as_array_mut) else {
        return;
    };
    for row in rows
        .iter()
        .filter(|r| r.bool_at("included") == Some(false) || r.bool_at("device_total") == Some(true))
    {
        let Some(id) = row.str_at("id") else { continue };
        if saved.get(id).is_none() {
            saved.set(
                id,
                Json::object([
                    ("name", row.str_at("name").unwrap_or("").into()),
                    ("days", Json::Object(vec![])),
                ]),
            );
        }
        let Some(days) = saved.get_mut(id).and_then(|v| v.get_mut("days")) else {
            continue;
        };
        for day in row
            .get("daily")
            .and_then(Json::as_array)
            .unwrap_or_default()
        {
            if let (Some(d), Some(t)) = (day.str_at("date"), day.str_at("tokens")) {
                if t.parse::<u128>().ok() > days.str_at(d).and_then(|old| old.parse().ok()) {
                    days.set(d, t.into());
                }
            }
        }
    }
    // A platform cannot be smaller than all dated owners after log rotation.
    let mut floors = BTreeMap::<(String, String), u128>::new();
    for (id, row) in saved.as_object().unwrap_or_default() {
        let Some((platform, key)) = id.split_once(':') else {
            continue;
        };
        if !nx_vault::credential::is_lower_hex_64(key) {
            continue;
        }
        for (date, t) in row
            .get("days")
            .and_then(Json::as_object)
            .unwrap_or_default()
        {
            let sum = floors
                .entry((platform.to_owned(), date.clone()))
                .or_default();
            *sum = sum.saturating_add(t.as_str().and_then(|v| v.parse().ok()).unwrap_or(0));
        }
    }
    for ((platform, date), sum) in floors {
        if let Some(days) = saved.get_mut(&platform).and_then(|v| v.get_mut("days")) {
            if sum > days.str_at(&date).and_then(|v| v.parse().ok()).unwrap_or(0) {
                days.set(&date, sum.to_string().into());
            }
        }
    }
    if saved != original {
        if let Ok(bytes) = saved.to_bytes() {
            if bytes.len() <= 2097152 {
                let _ = nx_vault::atomic::atomic_replace(&path, &bytes, true);
            }
        }
    }
    let mut platforms = HashSet::new();
    for (id, a) in saved.as_object().unwrap_or_default() {
        let (platform, key) = id.split_once(':').unwrap_or((id, ""));
        let device = platform == id;
        if !matches!(
            platform,
            "antigravity" | "dsh" | "gemini" | "copilot" | "opencode" | "zcode" | "claude"
        ) || (!device && !nx_vault::credential::is_lower_hex_64(key))
        {
            continue;
        }
        platforms.insert(platform);
        let mut daily = vec![];
        let mut total = 0u128;
        for (date, t) in a.get("days").and_then(Json::as_object).unwrap_or_default() {
            if date.as_str() < start || date.as_str() > end {
                continue;
            }
            if let Some(n) = t.as_str().and_then(|s| s.parse::<u128>().ok()) {
                total = total.saturating_add(n);
                daily.push(Json::object([
                    ("date", date.as_str().into()),
                    ("tokens", t.clone()),
                    ("complete", false.into()),
                ]));
            }
        }
        let pos = rows.iter().position(|r| r.str_at("id") == Some(id));
        if pos.is_some_and(|i| {
            rows[i]
                .str_at("tokens")
                .and_then(|v| v.parse::<u128>().ok())
                == Some(total)
        }) {
            continue;
        }
        let mut row = Json::object([
            ("name", a.str_at("name").unwrap_or(platform).into()),
            ("platform", platform.into()),
            ("id", id.as_str().into()),
            ("included", false.into()),
            ("daily", Json::Array(daily)),
            ("models", Json::Array(vec![])),
            ("costs", Json::Array(vec![])),
        ]);
        if device {
            if total == 0 {
                continue;
            }
            row.set("device_total", true.into());
            row.set("included", true.into());
        }
        if total > 0 {
            row.set("tokens", total.to_string().into());
            row.set("period_tokens", total.to_string().into());
        }
        if let Some(i) = pos {
            rows[i] = row;
        } else {
            rows.push(row);
        }
    }
    let devices = rows
        .iter()
        .filter(|r| r.bool_at("device_total") == Some(true))
        .cloned()
        .collect::<Vec<_>>();
    if let Some(stats) = report.get_mut("stats") {
        for row in devices {
            if let Some(p) = row.str_at("platform") {
                stats.set(p, row.clone());
            }
        }
    }
    if let Some(a) = report.get_mut("available") {
        for p in platforms {
            a.set(p, true.into());
        }
    }
}
fn identify(platform: &str, email: &str) -> Option<(String, String)> {
    let (agy, name) = agent_quota::email_key(email)?;
    let id = if platform == "antigravity" {
        agy
    } else {
        format!(
            "{platform}:{}",
            nx_vault::sha256::digest_hex(
                format!("{platform}:{}", email.to_ascii_lowercase()).as_bytes()
            )
        )
    };
    Some((id, name))
}
pub(super) fn owner(platform: &str, v: &Json, labels: &mut Labels) -> Option<String> {
    if platform == "copilot" {
        if let Some(user) = v
            .get("data")
            .and_then(|d| d.str_at("userLogin"))
            .or_else(|| v.str_at("userLogin"))
        {
            if !user.is_empty()
                && user.len() <= 39
                && user.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                let id = format!(
                    "copilot:{}",
                    nx_vault::sha256::digest_hex(user.to_ascii_lowercase().as_bytes())
                );
                labels.insert(
                    id.clone(),
                    (
                        platform.into(),
                        format!("{}***", &user[..user.len().min(3)]),
                    ),
                );
                return Some(id);
            }
        }
    }
    let email = v
        .str_at("accountEmail")
        .or_else(|| v.str_at("account_email"))
        .or_else(|| v.get("account")?.str_at("email"))?;
    let (id, name) = identify(platform, email)?;
    labels.insert(id.clone(), (platform.into(), name));
    Some(id)
}
pub(in crate::service) fn discover(home: &Path, data: &Path) {
    let path = data.join("agent-identities.json");
    let mut known = if path.exists() {
        let Some(k) = source(path.clone()) else {
            return;
        };
        k
    } else {
        Json::Object(vec![])
    };
    let original = known.clone();
    for platform in ["gemini", "claude", "copilot"] {
        let v = source(home.join(match platform {
            "gemini" => ".gemini/google_accounts.json",
            "claude" => ".claude.json",
            _ => ".copilot/config.json",
        }))
        .unwrap_or(Json::Null);
        let current = match platform {
            "gemini" => v.str_at("active"),
            "claude" => v.get("oauthAccount").and_then(|a| a.str_at("emailAddress")),
            _ => v.get("logged_in_user").and_then(|a| a.str_at("login")),
        };
        if let Some(existing) = known.as_object_mut() {
            for (_, item) in existing {
                if item.str_at("platform") == Some(platform) {
                    item.set("active", false.into());
                }
            }
        }
        let old = v
            .get("old")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(Json::as_str);
        let users = v
            .get("logged_in_users")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(|u| u.str_at("login"));
        for account in current.into_iter().chain(old).chain(users) {
            let (id, name) = if platform == "copilot" {
                if account.is_empty()
                    || account.len() > 39
                    || !account
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    continue;
                }
                (
                    format!(
                        "copilot:{}",
                        nx_vault::sha256::digest_hex(account.to_ascii_lowercase().as_bytes())
                    ),
                    format!("{}***", &account[..account.len().min(3)]),
                )
            } else {
                let Some(pair) = identify(platform, account) else {
                    continue;
                };
                pair
            };
            known.set(
                &id,
                Json::object([
                    ("name", name.into()),
                    ("platform", platform.into()),
                    (
                        "active",
                        current
                            .is_some_and(|s| s.eq_ignore_ascii_case(account))
                            .into(),
                    ),
                ]),
            );
        }
    }
    if known != original {
        if let Ok(bytes) = known.to_bytes() {
            if bytes.len() <= 2097152 {
                let _ = nx_vault::atomic::atomic_replace(&path, &bytes, true);
            }
        }
    }
}
pub(super) fn merge_known(data: &Path, rows: &mut Vec<Json>, available: &mut Json) {
    if let Some(v) = source(data.join("agent-identities.json")) {
        for (id, a) in v.as_object().unwrap_or_default() {
            let Some(platform @ ("claude" | "gemini" | "copilot")) = a.str_at("platform") else {
                continue;
            };
            if !id
                .strip_prefix(&format!("{platform}:"))
                .is_some_and(nx_vault::credential::is_lower_hex_64)
            {
                continue;
            }
            available.set(platform, true.into());
            if let Some(row) = rows.iter_mut().find(|r| r.str_at("id") == Some(id)) {
                row.set("active", a.bool_at("active").unwrap_or(false).into());
                continue;
            }
            rows.push(Json::object([
                ("platform", platform.into()),
                ("id", id.as_str().into()),
                ("name", a.str_at("name").unwrap_or(platform).into()),
                ("active", a.bool_at("active").unwrap_or(false).into()),
                ("included", false.into()),
                ("daily", Json::Array(vec![])),
                ("models", Json::Array(vec![])),
                ("costs", Json::Array(vec![])),
            ]));
        }
    }
}
pub(super) fn add(
    t: &mut Totals,
    date: &str,
    label: &str,
    input: u128,
    cached: u128,
    output: u128,
) {
    let total = input + output + cached;
    t.cost.record(label, input, cached, output, 0, 0);
    *t.models.entry(label.into()).or_default() += total;
    t.input += input;
    t.output += output;
    t.cached += cached;
    *t.daily.entry(date.into()).or_default() += total;
}
fn db_path(agent: &str, root: &Path) -> PathBuf {
    root.join(if agent == "zcode" {
        "db/db.sqlite"
    } else {
        "opencode.db"
    })
}

fn db_stamp(path: &Path, wal: &Path) -> io::Result<(FileStamp, Option<FileStamp>)> {
    nx_vault::atomic::assert_safe_path(path).map_err(io::Error::other)?;
    let db = FileStamp::read(&mut fs::File::open(path)?)?;
    nx_vault::atomic::assert_safe_path(wal).map_err(io::Error::other)?;
    let wal = match fs::File::open(wal) {
        Ok(mut file) => Some(FileStamp::read(&mut file)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok((db, wal))
}

fn read_db(agent: &str, path: &Path, mut emit: impl FnMut(Json)) -> bool {
    use crate::sqlite_ro::ReadOnlyConnection;
    if !path.is_file() || nx_vault::atomic::assert_safe_path(&path).is_err() {
        return false;
    }
    let Ok(db) = ReadOnlyConnection::open(&path) else {
        return false;
    };
    let sql = if agent == "zcode" {
        let Ok(cols) = db.table_columns("model_usage") else {
            return false;
        };
        let opt = |k: &str| {
            if cols.contains(k) {
                k.to_owned()
            } else {
                "NULL".into()
            }
        };
        format!("SELECT json_object('id',{},'attempt',{},'timestamp',completed_at,'accountEmail',{},'model',model_id,'input',input_tokens,'cached',{},'output',output_tokens,'write',{},'thoughts',{},'total',coalesce({},{})) AS counters FROM model_usage WHERE status='completed' ORDER BY completed_at",opt("logical_request_id"),opt("attempt_index"),opt("account_email"),opt("cache_read_input_tokens"),opt("cache_creation_input_tokens"),opt("reasoning_tokens"),opt("computed_total_tokens"),opt("provider_total_tokens"))
    } else {
        let (table, role) = if db.table_exists("session_message").unwrap_or(false) {
            ("session_message", "type")
        } else {
            ("message", "json_extract(data,'$.role')")
        };
        format!("SELECT json_object('id',id,'timestamp',coalesce(json_extract(data,'$.time.completed'),time_created),'accountEmail',coalesce(json_extract(data,'$.accountEmail'),json_extract(data,'$.account.email')),'model',coalesce(json_extract(data,'$.modelID'),json_extract(data,'$.model.id')),'input',json_extract(u,'$.input'),'cached',json_extract(u,'$.cache.read'),'write',json_extract(u,'$.cache.write'),'output',json_extract(u,'$.output'),'thoughts',json_extract(u,'$.reasoning'),'total',json_extract(u,'$.total')) AS counters FROM (SELECT id,time_created,data,coalesce(json_extract(data,'$.tokens'),json_extract(data,'$.usage.tokens'),json_extract(data,'$.usage')) u FROM {table} WHERE json_valid(data) AND {role}='assistant')")
    };
    use crate::sqlite_ro::SqlValue;
    let sql = format!("{sql} LIMIT 2048 OFFSET ?");
    let mut offset = 0;
    loop {
        let Ok(rows) = db.query(&sql, &[SqlValue::Integer(offset)]) else {
            return false;
        };
        let more = rows.len() == 2048;
        for row in rows {
            if let Some(event) = row.str("counters").and_then(|s| Json::parse(s).ok()) {
                emit(event);
            }
        }
        if !more {
            break;
        }
        offset += 2048;
    }
    true
}
pub(super) type Cache = HashMap<(&'static str, PathBuf), SourceCache>;

#[derive(Default)]
pub(super) struct SourceCache {
    files: HashMap<PathBuf, (FileStamp, Records)>,
    db: Option<((FileStamp, Option<FileStamp>), Records)>,
}

#[derive(Default)]
struct Records {
    labels: Labels,
    usage: Vec<Record>,
}

struct Record {
    seconds: i64,
    details: Details,
    key: Option<String>,
    attempt: i64,
    date: String,
    model: String,
    input: u128,
    cached: u128,
    output: u128,
    owner: Option<String>,
}

fn parse(agent: &str, mut read: impl FnMut(&mut dyn FnMut(Json)) -> bool) -> Option<Records> {
    let mut records = Records::default();
    let mut emit = |v: Json| {
        let stamp = v.get("timestamp").or_else(|| v.get("completedAt"));
        let Some(seconds) = stamp
            .and_then(|s| {
                s.as_str().and_then(timestamp).or_else(|| {
                    s.as_i64()
                        .map(|n| if n > 100000000000 { n / 1000 } else { n })
                })
            })
            .filter(|v| (0..4102444800).contains(v))
        else {
            return;
        };
        let date = local_day(seconds);
        let mut record = |model: &str, u: &Json| {
            let num = |a: &str, b: &str| {
                u.int_at(a)
                    .or_else(|| u.int_at(b))
                    .filter(|n| *n >= 0)
                    .map(|n| n as u128)
            };
            let (Some(mut i), Some(mut o)) =
                (num("input", "inputTokens"), num("output", "outputTokens"))
            else {
                return;
            };
            let c = num("cached", "cacheReadTokens").unwrap_or(0);
            let w = num("write", "cacheWriteTokens")
                .or_else(|| num("tool", "tool"))
                .unwrap_or(0);
            let r = num("thoughts", "reasoningTokens").unwrap_or(0);
            let n = num("total", "totalTokens");
            if agent == "gemini" {
                i = i.saturating_sub(c);
            }
            if agent == "copilot"
                || agent == "zcode" && n != Some(i + o + c + w) && n != Some(i + o + c + w + r)
            {
                i = i.saturating_sub(c + w);
            }
            i += w;
            if n == Some(i + c + o + r) || n.is_none() && matches!(agent, "gemini" | "opencode") {
                o += r;
            }
            if i + o + c == 0 {
                return;
            }
            let safe = if model.len() <= 64
                && [
                    "gemini", "gpt", "claude", "deepseek", "glm", "qwen", "kimi", "o3", "o4",
                ]
                .iter()
                .any(|p| model.starts_with(p))
                && !model.contains("sk-")
                && model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            {
                model
            } else {
                "未知模型"
            };
            let key = v
                .str_at("id")
                .or_else(|| v.str_at("requestId"))
                .map(|id| format!("id:{id}:{}", if agent == "copilot" { model } else { "" }))
                .map(|id| nx_vault::sha256::digest_hex(id.as_bytes()));
            records.usage.push(Record {
                seconds,
                details: Details::from_raw(u, num("write", "cacheWriteTokens").unwrap_or(0)),
                key,
                attempt: v.int_at("attempt").unwrap_or(0),
                date: date.clone(),
                model: safe.to_owned(),
                input: i,
                cached: c,
                output: o,
                owner: owner(agent, &v, &mut records.labels),
            });
        };
        if agent == "copilot" && v.str_at("type") == Some("session.shutdown") {
            for (m, u) in v
                .get_path(&["data", "modelMetrics"])
                .and_then(Json::as_object)
                .unwrap_or_default()
            {
                if let Some(t) = u.get("usage") {
                    record(m, t);
                }
            }
        } else if agent == "gemini" && v.str_at("type") == Some("gemini") {
            if let Some(t) = v.get("tokens") {
                record(v.str_at("model").unwrap_or(""), t);
            }
        } else if agent == "zcode" && v.str_at("status").unwrap_or("completed") == "completed" {
            if let Some(t) = v.get_path(&["response", "usage"]) {
                record(
                    v.get("model")
                        .and_then(|m| m.str_at("modelId"))
                        .unwrap_or(""),
                    t,
                );
            } else {
                record(v.str_at("model").unwrap_or(""), &v);
            }
        } else if agent == "opencode" {
            record(v.str_at("model").unwrap_or(""), &v);
        }
    };
    read(&mut emit).then_some(records)
}

pub(super) fn collect<'a>(
    agent: &'a str,
    root: &Path,
    start: &str,
    end: &str,
    totals: &mut BTreeMap<&'a str, Totals>,
    owners: &mut BTreeMap<String, Totals>,
    labels: &mut Labels,
    cache: &mut SourceCache,
    usage: &mut Usage,
) {
    let mut previous = std::mem::take(&mut cache.files);
    let mut paths_in_order = Vec::new();
    if matches!(agent, "opencode" | "zcode") {
        let path = db_path(agent, root);
        let wal = path.with_file_name(format!(
            "{}-wal",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
        cache.db = db_stamp(&path, &wal).ok().and_then(|stamp| {
            cache
                .db
                .take()
                .filter(|(old, _)| *old == stamp)
                .or_else(|| {
                    parse(agent, |emit| read_db(agent, &path, emit)).map(|records| (stamp, records))
                })
        });
    }
    if cache.db.is_none() {
        let mut paths = vec![if agent == "zcode" {
            root.join("rollout")
        } else {
            root.into()
        }];
        while let Some(p) = paths.pop() {
            if nx_vault::atomic::assert_safe_path(&p).is_err() {
                continue;
            }
            if p.is_dir() {
                if let Ok(dir) = fs::read_dir(&p) {
                    paths.extend(dir.flatten().map(|e| e.path()));
                }
                continue;
            }
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !match agent {
                "gemini" => {
                    name.starts_with("session-")
                        && (name.ends_with(".json") || name.ends_with(".jsonl"))
                        && p.parent()
                            .and_then(Path::file_name)
                            .is_some_and(|n| n == "chats")
                }
                "copilot" => name == "events.jsonl",
                "zcode" => name.starts_with("model-io-") && name.ends_with(".jsonl"),
                _ => false,
            } {
                continue;
            }
            let Ok(mut source) = fs::File::open(&p) else {
                continue;
            };
            let Ok(stamp) = FileStamp::read(&mut source) else {
                continue;
            };
            let entry = previous
                .remove(&p)
                .filter(|(old, _)| *old == stamp)
                .or_else(|| {
                    source.rewind().ok()?;
                    let json = p.extension().is_some_and(|extension| extension == "json");
                    parse(agent, |emit| read_file(agent, &source, json, emit))
                        .map(|records| (stamp, records))
                });
            if let Some(entry) = entry {
                paths_in_order.push(p.clone());
                cache.files.insert(p, entry);
            }
        }
    }
    let mut dedup: HashMap<&str, &Record> = HashMap::new();
    let mut add_record = |record: &Record| {
        let Record {
            date,
            model,
            input,
            cached,
            output,
            owner,
            ..
        } = record;
        usage.record(
            agent,
            Some(record.seconds),
            owner.as_deref(),
            model,
            *input,
            *cached,
            *output,
            record.details,
        );
        if date.as_str() < start || date.as_str() > end {
            return;
        }
        add(
            totals.entry(agent).or_default(),
            date,
            model,
            *input,
            *cached,
            *output,
        );
        if let Some(id) = owner {
            add(
                owners.entry(id.clone()).or_default(),
                date,
                model,
                *input,
                *cached,
                *output,
            );
        }
    };
    for records in cache.db.iter().map(|(_, records)| records).chain(
        paths_in_order
            .iter()
            .filter_map(|p| cache.files.get(p))
            .map(|(_, records)| records),
    ) {
        labels.extend(
            records
                .labels
                .iter()
                .map(|(id, label)| (id.clone(), label.clone())),
        );
        for record in &records.usage {
            if let Some(key) = &record.key {
                if dedup
                    .get(key.as_str())
                    .is_none_or(|old| old.attempt <= record.attempt)
                {
                    dedup.insert(key, record);
                }
            } else {
                add_record(record);
            }
        }
    }
    for record in dedup.into_values() {
        add_record(record);
    }
}

fn read_file(agent: &str, file: &fs::File, json: bool, emit: &mut dyn FnMut(Json)) -> bool {
    let mut reader = BufReader::new(file.take(512 << 20));
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let mut limit = reader.by_ref().take(16 << 20);
        let read = if json {
            limit.read_to_end(&mut buf)
        } else {
            limit.read_until(b'\n', &mut buf)
        };
        let Ok(size) = read else { return false };
        if size == 0 || size >= 16 << 20 {
            return true;
        }
        if let Ok(mut event) = Json::parse_bytes(&buf) {
            if agent == "gemini" {
                if let Some(Json::Array(events)) = event.remove("messages") {
                    for event in events {
                        emit(event);
                    }
                    continue;
                }
            }
            emit(event);
        }
    }
}

#[test]
fn item210_adapter_cache_reloads_same_size_and_mtime() {
    let root = std::env::temp_dir().join(format!("nx-adapter-{}", nx_vault::random_hex(8)));
    let chats = root.join("chats");
    fs::create_dir_all(&chats).unwrap();
    let path = chats.join("session-fixture.json");
    let write = |tokens: u32| {
        // Vary only the middle of the source so matching endpoints cannot pass.
        let padding = " ".repeat(72 * 1024);
        fs::write(
            &path,
            format!(
                r#"{padding}{{"type":"gemini","timestamp":"2026-12-20T10:00:00Z","tokens":{{"input":{tokens},"output":0}}}}{padding}"#
            ),
        )
        .unwrap();
    };
    let mut cache = ScanCache::default();
    let mut total = || {
        scan_cached(
            vec![("gemini", root.clone())],
            "2026-12-01",
            "2026-12-31",
            &mut cache,
        )
        .get_path(&["stats", "gemini", "tokens"])
        .and_then(Json::as_str)
        .unwrap()
        .to_owned()
    };
    write(5);
    assert_eq!(total(), "5");
    let original = fs::metadata(&path).unwrap();
    write(9);
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(original.modified().unwrap())
        .unwrap();
    let replaced = fs::metadata(&path).unwrap();
    assert_eq!(replaced.len(), original.len());
    assert_eq!(replaced.modified().unwrap(), original.modified().unwrap());
    assert_eq!(total(), "9");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn scan_and_reopen_multiple_accounts_without_current_login() {
    let dir = std::env::temp_dir().join(format!("nx-accounts-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let chats = dir.join(".gemini/tmp/test/chats");
    fs::create_dir_all(&chats).unwrap();
    let google = dir.join(".gemini/google_accounts.json");
    fs::write(&google, r#"{"active":"first@example.test"}"#).unwrap();
    discover(&dir, &dir);
    fs::write(&google, r#"{"active":"second@example.test"}"#).unwrap();
    discover(&dir, &dir);
    fs::write(chats.join("session-test.json"),r#"{"messages":[
        {"type":"gemini","id":"a","timestamp":"2026-12-20T10:00:00Z","accountEmail":"first@example.test","tokens":{"input":8,"cached":3,"output":4}},
        {"type":"gemini","id":"b","timestamp":"2026-12-20T10:00:00Z","accountEmail":"second@example.test","tokens":{"input":10,"output":4}},
        {"type":"gemini","id":"c","timestamp":"2026-12-20T10:00:00Z","tokens":{"input":10,"output":5}}
    ]}"#).unwrap();
    let start = "2026-12-01";
    let end = "2026-12-31";
    let mut r = scan(vec![("gemini", dir.join(".gemini/tmp"))], start, end);
    assert_eq!(
        r.get_path(&["stats", "gemini", "tokens"])
            .and_then(Json::as_str),
        Some("41")
    );
    remember(&dir, &mut r, start, end);
    remember(&dir, &mut r, start, end);
    let mut reopened = scan(vec![], start, end);
    remember(&dir, &mut reopened, start, end);
    enrich(&mut reopened, &dir);
    let rows = reopened.get("rows").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        reopened
            .get_path(&["stats", "gemini", "tokens"])
            .and_then(Json::as_str),
        Some("41")
    );
    for (active, n) in [(false, "12"), (true, "14")] {
        assert!(rows
            .iter()
            .any(|r| r.bool_at("active") == Some(active) && r.str_at("tokens") == Some(n)));
    }
    assert!(!reopened.to_compact().unwrap().contains("first@"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "read local fixture databases in NX_AGENT_SAMPLES"]
fn inspect_adapter_fixtures() {
    let home = PathBuf::from(std::env::var_os("NX_AGENT_SAMPLES").unwrap());
    let report = scan(
        ["zcode", "opencode", "copilot", "gemini"]
            .into_iter()
            .map(|k| (k, home.join(k)))
            .collect(),
        "2026-12-01",
        "2026-12-31",
    );
    for p in ["zcode", "opencode", "copilot", "gemini"] {
        assert_eq!(
            report
                .get_path(&["stats", p, "tokens"])
                .and_then(Json::as_str),
            Some("17"),
            "{p}"
        );
        assert!(
            report
                .get("rows")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r.str_at("platform") == Some(p)
                    && r.bool_at("included") == Some(false)
                    && r.str_at("tokens") == Some("17")),
            "{p}"
        );
    }
}
