use super::*;
use crate::ports::empty_agent_usage_report;
use crate::service::mobile_ledger::{Details, Usage};
use nx_vault::account_date::local_day;
#[cfg(windows)]
use nx_vault::{file_identity, FileIdentity};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    sync::{mpsc, Arc},
};
#[derive(Default)]
pub(in crate::service) struct Cache {
    usage: Option<Arc<Usage>>,
    work: Option<mpsc::Receiver<(i64, Option<Json>, ScanCache)>>,
    files: ScanCache,
    ready: HashMap<i64, (i64, Json)>,
}
impl Cache {
    fn drain(&mut self, now: i64) {
        if let Some(rx) = &self.work {
            match rx.try_recv() {
                Ok((period, data, mut files)) => {
                    // File stamps are reusable even if another file failed. Only
                    // publish a complete scan, including its capture timestamp.
                    let usage = std::mem::take(&mut files.usage);
                    if let Some(report) = data {
                        self.usage = Some(Arc::new(usage));
                        self.ready.insert(period, (now, report));
                    }
                    self.files = files;
                    self.work = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.work = None,
                _ => {}
            }
        }
    }
    // Never fall back to reading agent-usage.json on the mobile request thread.
    pub(in crate::service) fn ledger(
        &mut self,
        store: &Store,
        now: i64,
        home: Option<PathBuf>,
    ) -> Option<Arc<Usage>> {
        self.drain(now);
        if self.usage.as_ref().is_none_or(|v| now - v.captured >= 30) {
            self.start_scan(store, 30, now, home);
        }
        self.usage.clone()
    }

    pub(super) fn prefetch(&mut self, store: &Store, now: i64, home: PathBuf) {
        self.drain(now);
        if self.work.is_none()
            && self
                .ready
                .get(&30)
                .is_none_or(|(t, _)| !(0..86400).contains(&(now - *t)))
        {
            let _ = self.read(store, 30, now, false, Some(home));
        }
    }
    pub(super) fn read(
        &mut self,
        s: &Store,
        days: i64,
        now: i64,
        force: bool,
        home: Option<PathBuf>,
    ) -> Json {
        self.drain(now);
        if force {
            if let Some((stamp, _)) = self.ready.get_mut(&days) {
                *stamp = 0;
            }
        }
        if let Some((stamp, v)) = self.ready.get(&days) {
            if (0..300).contains(&(now - *stamp)) {
                return v.clone();
            }
        }
        self.start_scan(s, days, now, home);
        // Serve the last matching period immediately, even during a forced refresh.
        let mut out = self
            .ready
            .get(&days)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| cached(s.data_dir(), days));
        out.set("pending", true.into());
        out.set("scanning", true.into());
        out
    }

    fn start_scan(&mut self, s: &Store, days: i64, now: i64, home: Option<PathBuf>) {
        if self.work.is_none() {
            let mut roots = vec![
                ("codex", s.codex_home().join("sessions")),
                ("codex", s.codex_home().join("archived_sessions")),
            ];
            if let Some(home) = home {
                if let Some(orca) = std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .filter(|p| p.starts_with(&home))
                {
                    roots.push(("antigravity", orca.join("orca/agy-sessions")));
                }
                roots.extend([
                    ("claude", home.join(".claude/projects")),
                    ("opencode", home.join(".local/share/opencode")),
                    ("gemini", home.join(".gemini/tmp")),
                    ("zcode", home.join(".zcode/v2")),
                    ("copilot", home.join(".copilot/session-state")),
                    ("dsh", home.join(".dsh/sessions")),
                    ("antigravity", home.join(".gemini/antigravity/brain")),
                    ("antigravity", home.join(".gemini/antigravity-cli/brain")),
                ]);
            }
            let path = s.data_dir().join("agent-usage.json");
            let (tx, rx) = mpsc::channel();
            self.work = Some(rx);
            let mut files = std::mem::take(&mut self.files);
            std::thread::spawn(move || {
                let start = local_day(now - (days - 1) * 86400);
                let end = local_day(now);
                let Some(mut report) = try_scan_cached(roots, &start, &end, &mut files) else {
                    let _ = tx.send((days, None, files));
                    return;
                };
                if let Some(data) = path.parent() {
                    adapters::remember(data, &mut report, &start, &end);
                }
                if let Some(period) = period_key(days) {
                    if report
                        .get("available")
                        .and_then(Json::as_object)
                        .is_some_and(|a| !a.is_empty())
                    {
                        let mut saved = source(path.clone()).unwrap_or(Json::Object(vec![]));
                        saved.set(period, report.clone());
                        if let Ok(bytes) = saved.to_bytes() {
                            if bytes.len() <= 2_097_152 {
                                let _ = nx_vault::atomic::atomic_replace(&path, &bytes, true);
                            }
                        }
                    }
                }
                files.usage.captured = now;
                let _ = tx.send((days, Some(report), files));
            });
        }
    }
}
#[derive(Default)]
struct Totals {
    input: u128,
    output: u128,
    cached: u128,
    daily: BTreeMap<String, u128>,
    cost: super::pricing::Cost,
    models: BTreeMap<String, u128>,
}
// DSH appends independent zstd frames. Bound both decompression and line sizes.
struct Frames(BufReader<fs::File>, std::io::Cursor<Vec<u8>>);
impl Read for Frames {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.1.read(out)?;
            if n != 0 || out.is_empty() || self.0.fill_buf()?.is_empty() {
                return Ok(n);
            }
            let mut frame =
                ruzstd::decoding::StreamingDecoder::new_with_max_window_size(&mut self.0, 32 << 20)
                    .map_err(std::io::Error::other)?;
            self.1.set_position(0);
            self.1.get_mut().clear();
            (&mut frame)
                .take((64 << 20) + 1)
                .read_to_end(self.1.get_mut())?;
            if self.1.get_ref().len() > 64 << 20 {
                return Err(std::io::Error::other("frame too large"));
            }
        }
    }
}
#[path = "agent_adapters.rs"]
pub(super) mod adapters;

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
    change_time: (i64, i64),
}

#[cfg(unix)]
impl FileIdentity {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;

        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            change_time: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: std::time::SystemTime,
    size: u64,
    digest: [u8; 32],
    #[cfg(any(windows, unix))]
    identity: FileIdentity,
}

impl FileStamp {
    fn read(file: &mut fs::File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        let modified = metadata.modified()?;
        let size = metadata.len();
        #[cfg(windows)]
        let identity = file_identity(file)?;
        #[cfg(unix)]
        let identity = FileIdentity::from_metadata(&metadata);
        let digest = Self::sample_digest(file, size)?;
        let metadata = file.metadata()?;
        let changed = metadata.len() != size || metadata.modified()? != modified;
        #[cfg(unix)]
        let changed = changed || FileIdentity::from_metadata(&metadata) != identity;
        if changed {
            return Err(io::Error::other("usage source changed while reading"));
        }
        Ok(Self {
            modified,
            size,
            digest,
            #[cfg(any(windows, unix))]
            identity,
        })
    }

    fn sample_digest(file: &mut (impl Read + Seek), size: u64) -> io::Result<[u8; 32]> {
        let mut sample = [0; 8 * 1024];
        let length = if size <= sample.len() as u64 {
            file.rewind()?;
            let length = size as usize;
            file.read_exact(&mut sample[..length])?;
            length
        } else {
            // Cover the middle as well as both ends with a fixed read budget.
            let (head, rest) = sample.split_at_mut(2 * 1024);
            let (middle, tail) = rest.split_at_mut(4 * 1024);
            for (offset, bytes) in [
                (0, head),
                (size / 2 - middle.len() as u64 / 2, middle),
                (size - tail.len() as u64, tail),
            ] {
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(bytes)?;
            }
            sample.len()
        };
        Ok(Sha256::digest(&sample[..length]).into())
    }
}

#[derive(Default)]
struct ScanCache {
    usage: Usage,
    logs: HashMap<(&'static str, PathBuf), (FileStamp, LogFile)>,
    adapters: adapters::Cache,
}

struct LogFile {
    events: Vec<LogUsage>,
    session: Option<String>,
    labels: BTreeMap<String, (String, String)>,
}

struct LogUsage {
    seconds: Option<i64>,
    details: Details,
    date: String,
    label: String,
    key: Option<String>,
    owner: Option<String>,
    input: u128,
    cached: u128,
    output: u128,
    write: u128,
    hour: u128,
}

fn read_log(agent: &str, path: &Path, file: fs::File) -> Option<LogFile> {
    let input: Box<dyn Read> =
        if agent == "dsh" && path.extension().is_some_and(|e| e == "zstd" || e == "zst") {
            Box::new(Frames(
                BufReader::new(file),
                std::io::Cursor::new(Vec::new()),
            ))
        } else {
            Box::new(file)
        };
    let mut reader = BufReader::new(input.take(512 * 1024 * 1024));
    let mut line = vec![];
    let mut owner = None;
    let mut labels = BTreeMap::new();
    let mut previous = 0;
    let mut model = String::new();
    let max_line = if agent == "dsh" {
        4 * 1024 * 1024
    } else {
        1024 * 1024
    };
    let mut skip = false;
    let mut session = None;
    let mut events = Vec::new();
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(max_line as u64)
            .read_until(b'\n', &mut line)
            .ok()?
            == 0
        {
            break;
        }
        let more = line.len() == max_line && line.last() != Some(&b'\n');
        if skip || more {
            skip = more;
            continue;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        if !text.contains("turn_context")
            && !(agent == "dsh" && text.contains("session"))
            && !text.contains("request/context")
            && !text.contains("model/selection")
            && !text.contains("session_meta")
            && !text.contains("token_count")
            && !text.contains("assistant/message")
            && !text.contains("input_tokens")
        {
            continue;
        }
        let Ok(event) = Json::parse_bytes(&line) else {
            continue;
        };
        if agent == "dsh" && event.str_at("type") == Some("session") {
            session = event.str_at("id").map(str::to_owned);
            continue;
        }
        if agent == "codex" && event.str_at("type") == Some("session_meta") {
            owner = event.get("payload").and_then(|p| {
                let user = p.str_at("user_id")?;
                let workspace = p.str_at("account_id")?;
                if [user, workspace]
                    .iter()
                    .any(|s| s.is_empty() || s.contains('|'))
                {
                    return None;
                }
                Some(nx_vault::sha256::digest_hex(
                    format!("{user}|{workspace}").as_bytes(),
                ))
            });
            continue;
        }
        if matches!(
            event.str_at("type"),
            Some("turn_context" | "request/context" | "model/selection")
        ) {
            model = event
                .get("payload")
                .or_else(|| event.get("data"))
                .and_then(|p| p.str_at("model"))
                .unwrap_or_default()
                .to_owned();
            continue;
        }
        let stamp = event
            .str_at("timestamp")
            .or_else(|| event.str_at("created_at"))
            .or_else(|| event.str_at("time"));
        let date = match stamp.and_then(|s| s.get(..10)) {
            Some(d) => stamp
                .and_then(timestamp)
                .map(local_day)
                .unwrap_or_else(|| d.to_owned()),
            None => match event.int_at("time") {
                Some(ms) => local_day(ms / 1000),
                None => continue,
            },
        };
        let (raw, subtract) = match agent {
            "codex"
                if event.get_path(&["payload", "type"]).and_then(Json::as_str)
                    == Some("token_count") =>
            {
                let Some(info) = event.get_path(&["payload", "info"]) else {
                    continue;
                };
                let Some(total) = info
                    .get("total_token_usage")
                    .and_then(|v| v.int_at("total_tokens"))
                else {
                    continue;
                };
                let Some(last) = info.get("last_token_usage") else {
                    continue;
                };
                let delta = total.saturating_sub(previous);
                previous = total;
                if delta == 0 || delta > 0 && Some(delta) != last.int_at("total_tokens") {
                    continue;
                }
                (last, true)
            }
            "dsh" if event.str_at("type") == Some("assistant/message") => (
                event.get_path(&["data", "usage"]).unwrap_or(&Json::Null),
                false,
            ),
            "claude" if event.str_at("type") == Some("assistant") => (
                event.get_path(&["message", "usage"]).unwrap_or(&Json::Null),
                false,
            ),
            "antigravity"
                if event.str_at("type") == Some("PLANNER_RESPONSE")
                    && event.str_at("status") == Some("DONE")
                    && event.str_at("source") == Some("MODEL") =>
            {
                (
                    &event,
                    event.int_at("total_tokens")
                        == event
                            .int_at("input_tokens")
                            .zip(event.int_at("output_tokens"))
                            .and_then(|(i, o)| i.checked_add(o)),
                )
            }
            _ => continue,
        };
        if !date.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            continue;
        }
        let num = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| raw.int_at(k))
                .unwrap_or_default()
                .max(0) as u128
        };
        let cached = num(&[
            "cached_input_tokens",
            "cache_read_input_tokens",
            "cacheReadTokens",
            "cache_read_tokens",
        ]);
        let input = num(&["input_tokens", "inputTokens"]) + num(&["cache_creation_input_tokens"]);
        let output = num(&["output_tokens", "outputTokens"]);
        let Some(input) = input.checked_sub(if subtract { cached } else { 0 }) else {
            continue;
        };
        let total = input + cached + output;
        if total == 0
            || (agent == "dsh"
                && raw
                    .int_at("totalTokens")
                    .is_some_and(|n| n as u128 != total))
            || (agent == "antigravity"
                && raw
                    .int_at("total_tokens")
                    .is_some_and(|n| n as u128 != total))
        {
            continue;
        }
        let key = match agent {
            "antigravity" => event.int_at("step_index").map(|i| {
                format!(
                    "ag:{stamp:?}:{i}:{:?}:{input}:{cached}:{output}",
                    event.str_at("model")
                )
            }),
            "claude" => event
                .get("message")
                .and_then(|m| m.str_at("id"))
                .map(|id| format!("claude:{id}")),
            _ => None,
        };
        let key = if agent == "dsh" {
            event
                .get_path(&["data", "turn"])
                .zip(event.get_path(&["data", "step"]))
                .filter(|(turn, step)| {
                    [*turn, *step]
                        .iter()
                        .all(|v| matches!(v, Json::Int(_) | Json::Str(_)))
                })
                .map(|(turn, step)| format!("{turn:?}:{step:?}"))
        } else {
            Some(nx_vault::sha256::digest_hex(
                key.as_ref().map_or(&line[..], |v| v.as_bytes()),
            ))
        };
        let raw_model = event
            .str_at("model")
            .or_else(|| {
                event
                    .get("data")
                    .or_else(|| event.get("message"))
                    .and_then(|p| p.str_at("model"))
            })
            .unwrap_or(&model)
            .to_ascii_lowercase();
        let label = if raw_model.len() <= 64
            && !raw_model.contains("sk-")
            && [
                "gpt", "deepseek", "claude", "gemini", "qwen", "kimi", "glm", "o1", "o3", "o4",
            ]
            .iter()
            .any(|x| raw_model.starts_with(x))
            && raw_model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        {
            raw_model
        } else {
            "未知模型".into()
        };
        if agent != "codex" {
            owner = adapters::owner(agent, &event, &mut labels);
        }
        let write = num(&["cache_creation_input_tokens"]);
        let hour = raw
            .get("cache_creation")
            .and_then(|c| c.int_at("ephemeral_1h_input_tokens"))
            .unwrap_or(0)
            .max(0) as u128;
        events.push(LogUsage {
            seconds: stamp
                .and_then(timestamp)
                .or_else(|| event.int_at("time").map(|ms| ms / 1000)),
            details: Details::from_raw(raw, write),
            date,
            label,
            key,
            owner: owner.clone(),
            input,
            cached,
            output,
            write,
            hour,
        });
    }
    Some(LogFile {
        events,
        session,
        labels,
    })
}

#[cfg(test)]
fn scan(roots: Vec<(&'static str, PathBuf)>, start: &str, end: &str) -> Json {
    scan_cached(roots, start, end, &mut ScanCache::default())
}

#[cfg(test)]
fn scan_cached(
    roots: Vec<(&'static str, PathBuf)>,
    start: &str,
    end: &str,
    cache: &mut ScanCache,
) -> Json {
    try_scan_cached(roots, start, end, cache).expect("complete fixture scan")
}

// Missing optional roots are normal. After enumeration, losing access to
// any entry makes absence ambiguous and must not produce ledger deletions.
fn next_file(root: &Path, paths: &mut Vec<PathBuf>) -> io::Result<Option<PathBuf>> {
    while let Some(path) = paths.pop() {
        match nx_vault::atomic::assert_safe_path(&path) {
            Ok(_) => {}
            Err(nx_vault::Error::Io(error)) => return Err(error),
            Err(_) => continue, // Exclude links and reparse points as before.
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) if path == root && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if metadata.is_dir() {
            for entry in fs::read_dir(path)? {
                paths.push(entry?.path());
            }
        } else if metadata.is_file() {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn try_scan_cached(
    roots: Vec<(&'static str, PathBuf)>,
    start: &str,
    end: &str,
    cache: &mut ScanCache,
) -> Option<Json> {
    cache.usage = Usage::default();
    let mut totals = BTreeMap::<&str, Totals>::new();
    let mut labels = BTreeMap::new();
    let mut owners = BTreeMap::<String, Totals>::new();
    let mut seen = HashSet::new();
    let mut previous = std::mem::take(&mut cache.logs);
    let mut previous_adapters = std::mem::take(&mut cache.adapters);
    for (agent, root) in roots {
        if matches!(agent, "zcode" | "opencode" | "gemini" | "copilot") {
            let files = cache
                .adapters
                .entry((agent, root.clone()))
                .or_insert_with(|| {
                    previous_adapters
                        .remove(&(agent, root.clone()))
                        .unwrap_or_default()
                });
            adapters::collect(
                agent,
                &root,
                start,
                end,
                &mut totals,
                &mut owners,
                &mut labels,
                files,
                &mut cache.usage,
            )?;
            continue;
        }
        let mut paths = vec![root.clone()];
        while let Some(path) = next_file(&root, &mut paths).ok()? {
            if path.extension().is_none_or(|e| {
                e != "jsonl"
                    && !(agent == "dsh" && (e == "zstd" || e == "zst"))
                    && !(agent == "antigravity" && e == "json")
            }) {
                continue;
            }
            if agent == "codex"
                && !path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .starts_with("rollout-")
            {
                continue;
            }

            let mut source = fs::File::open(&path).ok()?;
            let stamp = FileStamp::read(&mut source).ok()?;
            let key = (agent, path);
            let file = previous
                .remove(&key)
                .filter(|(old, _)| *old == stamp)
                .or_else(|| {
                    source.rewind().ok()?;
                    read_log(agent, &key.1, source).map(|file| (stamp, file))
                })?;
            let file = &cache.logs.entry(key).or_insert(file).1;
            labels.extend(
                file.labels
                    .iter()
                    .map(|(id, label)| (id.clone(), label.clone())),
            );
            let mut committed = HashMap::new();
            let mut add = |event: &LogUsage, committed: bool| {
                let LogUsage {
                    date,
                    label,
                    owner,
                    input,
                    cached,
                    output,
                    write,
                    hour,
                    ..
                } = event;
                // No guessed offset for timestamp strings without an unambiguous zone.
                if event.seconds.is_none() && nx_vault::account_date::valid_date(date) {
                    cache.usage.missing.insert(date.clone());
                }
                cache.usage.record(
                    agent,
                    event.seconds,
                    owner.as_deref(),
                    label,
                    *input,
                    *cached,
                    *output,
                    event.details,
                );
                if date.as_str() < start || date.as_str() > end {
                    return;
                }
                if let Some(id) = owner {
                    adapters::add(
                        owners.entry(id.clone()).or_default(),
                        date,
                        label,
                        *input,
                        *cached,
                        *output,
                    );
                }
                let t = totals.entry(agent).or_default();
                let total = input + cached + output;
                t.cost.record(
                    label,
                    *input,
                    *cached,
                    *output,
                    if committed { 0 } else { *write },
                    if committed { 0 } else { (*hour).min(*write) },
                );
                *t.models.entry(label.clone()).or_default() += total;
                t.input += input;
                t.cached += cached;
                t.output += output;
                *t.daily.entry(date.clone()).or_default() += total;
            };
            for event in &file.events {
                if agent == "dsh" {
                    if let Some(key) = &event.key {
                        committed.insert(key, event);
                        continue;
                    }
                } else if event
                    .key
                    .as_ref()
                    .is_some_and(|key| !seen.insert(key.clone()))
                {
                    continue;
                }
                add(event, false);
            }
            for (step, event) in committed {
                if file
                    .session
                    .as_ref()
                    .is_some_and(|session| !seen.insert(format!("dsh:{session}:{step}")))
                {
                    continue;
                }
                add(event, true);
            }
        }
    }
    let mut report = empty_agent_usage_report();
    let mut combined = super::pricing::Cost::default();
    for t in totals.values() {
        combined.merge(&t.cost)
    }
    report.set("costs", combined.report());
    let mut stats = Json::Object(vec![]);
    let mut available = Json::Object(vec![]);
    let mut rows = vec![];
    let mut per_account = Json::Object(vec![]);
    for (name, t) in totals.into_iter().chain(
        owners
            .iter_mut()
            .map(|(name, t)| (name.as_str(), std::mem::take(t))),
    ) {
        let daily = t
            .daily
            .into_iter()
            .map(|(date, n)| {
                Json::object([
                    ("date", date.into()),
                    ("tokens", n.to_string().into()),
                    ("complete", true.into()),
                ])
            })
            .collect();
        let total = (t.input + t.output + t.cached).to_string();
        let mut models = t.models.into_iter().collect::<Vec<_>>();
        models.sort_by_key(|v| std::cmp::Reverse(v.1));
        // Subject-level ranking happens after all Antigravity aliases are merged.
        let model_limit = if name.starts_with("antigravity:") {
            models.len()
        } else {
            5
        };
        let models = models
            .into_iter()
            .take(model_limit)
            .map(|(m, n)| Json::object([("name", m.into()), ("tokens", n.to_string().into())]))
            .collect();
        let mut row = Json::object([
            ("tokens", Json::from(&total)),
            ("input", t.input.to_string().into()),
            ("output", t.output.to_string().into()),
            ("cached", t.cached.to_string().into()),
            ("daily", Json::Array(daily)),
            ("models", Json::Array(models)),
            ("costs", t.cost.report()),
        ]);
        if name.len() == 64 {
            per_account.set(name, row);
            continue;
        }
        if let Some((platform, label)) = labels.get(name) {
            row.set("name", Json::from(label.as_str()));
            row.set("platform", Json::from(platform.as_str()));
            row.set("id", name.into());
            row.set("period_tokens", total.into());
            row.set("included", false.into());
            rows.push(row);
            continue;
        }
        stats.set(name, row.clone());
        available.set(name, true.into());
        if name == "codex" {
            continue;
        }
        row.set("platform", name.into());
        row.set("name", name.into());
        row.set("id", name.into());
        row.set("period_tokens", total.into());
        row.set("device_total", true.into());
        row.set("included", true.into());
        rows.push(row)
    }
    report.set("available", available);
    stats.set("codex_accounts", per_account);
    report.set("stats", stats);
    report.set("rows", Json::Array(rows));
    Some(report)
}

fn period_key(days: i64) -> Option<&'static str> {
    match days {
        7 => Some("7"),
        30 => Some("30"),
        180 => Some("180"),
        n if n > 3650 => Some("all"),
        _ => None,
    }
}

pub(crate) fn cached(data: &Path, days: i64) -> Json {
    period_key(days)
        .and_then(|period| {
            let saved = source(data.join("agent-usage.json"))?;
            let result = crate::service::project_usage_report(saved.get(period)?);
            result.get("rows")?.as_array()?;
            result.get("available")?.as_object()?;
            Some(result)
        })
        .unwrap_or_else(empty_agent_usage_report)
}

pub(super) fn source(path: PathBuf) -> Option<Json> {
    nx_vault::atomic::assert_safe_path(&path).ok()?;
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(2_097_153).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 2_097_152 {
        return None;
    }
    Json::parse_bytes(&bytes).ok()
}
pub(crate) fn enrich(report: &mut Json, data: &std::path::Path) {
    let mut rows = report
        .get("rows")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .to_vec();
    let mut available = report
        .get("available")
        .cloned()
        .unwrap_or(Json::Object(vec![]));
    for (agent, file) in [
        ("antigravity", "agent-quota.json"),
        ("dsh", "dsh-balance.json"),
        ("zcode", "zcode-quota.json"),
    ] {
        let Some(src) = source(data.join(file)) else {
            continue;
        };
        let src = if agent == "zcode" {
            src.get("quota").cloned().unwrap_or(src)
        } else {
            src
        };
        let mut accounts = vec![];
        let mut ids = HashSet::new();
        let usage_ids = src.get("usage_ids").cloned();
        if agent == "antigravity" {
            for entry in src
                .get("accounts")
                .and_then(Json::as_array)
                .unwrap_or_default()
            {
                if src.bool_at("orca_managed").is_none()
                    && src.int_at("version") != Some(2)
                    && entry.str_at("source") != Some("agy")
                {
                    continue;
                }
                let Some(id) = entry.str_at("id").filter(|v| {
                    v.strip_prefix("antigravity:").is_some_and(|hash| {
                        hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())
                    })
                }) else {
                    continue;
                };
                if !ids.insert(id) {
                    continue;
                }
                let mut account = Json::object([
                    ("id", id.into()),
                    ("name", entry.str_at("name").unwrap_or(agent).into()),
                    ("platform", agent.into()),
                    ("stale", true.into()),
                    ("included", false.into()),
                ]);
                account.set("active", entry.bool_at("active").unwrap_or(false).into());
                if let Some(q) = src.get_path(&["snapshots", id]) {
                    let mut quota = q.clone();
                    let active = entry.bool_at("active") == Some(true);
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs() as i64;
                    let stale = entry.bool_at("failed") == Some(true)
                        || q.bool_at("stale") == Some(true)
                        || !active
                        || q.int_at("updated_at")
                            .is_none_or(|t| !(0..=300).contains(&(now - t)));
                    quota.set("stale", stale.into());
                    account.set("stale", stale.into());
                    account.set("quota", quota)
                }
                accounts.push(account);
            }
        }
        if agent == "dsh" {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            for (id, record) in src
                .get("wallet_history")
                .and_then(Json::as_object)
                .unwrap_or_default()
            {
                if !nx_vault::credential::is_lower_hex_64(id) {
                    continue;
                }
                let active = src.str_at("wallet_id") == Some(id.as_str());
                let mut row = record.clone();
                row.set("platform", "dsh".into());
                row.set("id", format!("dsh:grant:{id}").into());
                row.set("grant_only", true.into());
                row.set("name", format!("钱包授权 · {}", &id[..8]).into());
                row.set("active", active.into());
                row.set("included", false.into());
                row.set(
                    "stale",
                    (record.str_at("wallet_status") != Some("ready")
                        || record
                            .int_at("wallet_at")
                            .is_none_or(|t| !(0..300).contains(&(now - t))))
                    .into(),
                );
                if active {
                    for key in ["route", "balances"] {
                        if let Some(v) = src.get(key) {
                            row.set(key, v.clone())
                        }
                    }
                }
                accounts.push(row);
            }
        }
        if accounts.is_empty()
            && (if agent == "dsh" {
                src.get("wallet_id").is_none()
                    && !matches!(
                        src.str_at("route"),
                        Some("custom" | "official" | "tsinghua")
                    )
            } else {
                src.get("groups")
                    .and_then(Json::as_array)
                    .is_none_or(|a| a.is_empty())
            })
        {
            continue;
        }
        available.set(agent, true.into());
        let pos = rows.iter().position(|r| r.str_at("id") == Some(agent));
        if !accounts.is_empty() {
            if agent == "antigravity" {
                if let Some(i) = pos {
                    report.set("device_usage", rows.remove(i));
                }
            }
        } else {
            let mut row = if agent == "dsh" {
                src
            } else {
                Json::object([("quota", src)])
            };
            if let Some(i) = pos {
                let mut existing = rows.remove(i);
                for key in [
                    "quota",
                    "wallets",
                    "wallet_status",
                    "wallet_at",
                    "balances",
                    "updated_at",
                    "route",
                ] {
                    if let Some(v) = row.get(key) {
                        existing.set(key, v.clone())
                    }
                }
                row = existing;
            }
            for k in ["id", "name", "platform"] {
                row.set(k, agent.into())
            }
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            let stale = agent != "dsh"
                || row
                    .int_at("wallet_at")
                    .is_none_or(|t| !(0..=300).contains(&(now - t)));
            row.set("stale", stale.into());
            accounts.push(row);
        }
        for row in &mut accounts {
            merge_account_usage(
                row,
                &mut rows,
                usage_ids.as_ref().filter(|_| agent == "antigravity"),
            );
        }
        rows.extend(
            crate::service::project_usage_report(&Json::object([("rows", Json::Array(accounts))]))
                .get("rows")
                .and_then(Json::as_array)
                .unwrap_or_default()
                .iter()
                .cloned(),
        );
    }
    #[cfg(windows)]
    zcode::enrich(data, &mut rows, &mut available);
    adapters::merge_known(data, &mut rows, &mut available);
    report.set("rows", Json::Array(rows));
    report.set("available", available);
}

fn merge_account_usage(account: &mut Json, rows: &mut Vec<Json>, aliases: Option<&Json>) {
    const COUNTERS: [&str; 5] = ["tokens", "input", "output", "cached", "period_tokens"];
    const DETAILS: [&str; 3] = ["daily", "models", "costs"];
    let id = account.str_at("id");
    let usages: Vec<_> = rows
        .extract_if(.., |row| {
            row.str_at("id").is_some_and(|key| {
                Some(key) == id || aliases.and_then(|aliases| aliases.str_at(key)) == id
            })
        })
        .collect();
    if let [usage] = usages.as_slice() {
        for field in COUNTERS.into_iter().chain(DETAILS) {
            if let Some(value) = usage.get(field) {
                account.set(field, value.clone());
            }
        }
    } else if !usages.is_empty() {
        for field in COUNTERS {
            let total = usages
                .iter()
                .filter_map(|row| token_count(row, field))
                .reduce(u128::saturating_add);
            if let Some(total) = total {
                account.set(field, total.to_string().into());
            }
        }
        for (field, key) in [("daily", "date"), ("models", "name")] {
            let mut buckets = BTreeMap::<&str, (u128, bool)>::new();
            for bucket in usages.iter().flat_map(|row| usage_detail(row, field)) {
                if let (Some(label), Some(count)) =
                    (bucket.str_at(key), token_count(bucket, "tokens"))
                {
                    let (tokens, complete) = buckets.entry(label).or_insert((0, true));
                    *tokens = tokens.saturating_add(count);
                    *complete &= bucket.bool_at("complete") == Some(true);
                }
            }
            let buckets = buckets.into_iter().map(|(label, (tokens, complete))| {
                let mut bucket =
                    Json::object([(key, label.into()), ("tokens", tokens.to_string().into())]);
                if field == "daily" {
                    bucket.set("complete", complete.into());
                }
                bucket
            });
            account.set(field, Json::Array(buckets.collect()));
        }
        let mut cost = super::pricing::Cost::default();
        for entry in usages.iter().flat_map(|row| usage_detail(row, "costs")) {
            cost.add_report_entry(entry);
        }
        account.set("costs", cost.report());
    }
    for field in DETAILS {
        if account.get(field).and_then(Json::as_array).is_none() {
            account.set(field, Json::Array(vec![]));
        }
    }
}

fn usage_detail<'a>(row: &'a Json, key: &str) -> &'a [Json] {
    row.get(key).and_then(Json::as_array).unwrap_or_default()
}

fn token_count(row: &Json, key: &str) -> Option<u128> {
    row.str_at(key)
        .and_then(|value| value.parse().ok())
        .or_else(|| row.int_at(key).and_then(|value| value.try_into().ok()))
}

#[test]
fn quota_boundary_merges_all_subject_alias_usage() {
    let mut account = Json::parse(r#"{"id":"subject","active":true}"#).unwrap();
    let aliases = Json::parse(r#"{"first-email":"subject","second-email":"subject"}"#).unwrap();
    let mut rows = Json::parse(r#"[
        {"id":"first-email","tokens":"30","input":"20","output":"9","cached":"1","period_tokens":"30",
         "daily":[{"date":"2026-12-21","tokens":"30","complete":true}],
         "models":[{"name":"shared","tokens":"30"}],
         "costs":[{"currency":"USD","amount":"0.32","amount_min":"0.20","unpriced_models":["missing"]}]},
        {"id":"second-email","tokens":"50","input":"35","output":"10","cached":"5","period_tokens":"50",
         "daily":[{"date":"2026-12-21","tokens":"10","complete":false},{"date":"2026-12-22","tokens":"40","complete":true}],
         "models":[{"name":"shared","tokens":"10"},{"name":"other","tokens":"40"}],
         "costs":[{"currency":"USD","amount":"0.18","unpriced_models":["missing","unknown"]}]},
        {"id":"subject","tokens":"3"}, {"id":"unmapped-email","tokens":"99"}
    ]"#).unwrap().as_array().unwrap().to_vec();
    merge_account_usage(&mut account, &mut rows, Some(&aliases));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].str_at("id"), Some("unmapped-email"));
    assert_eq!(account.bool_at("active"), Some(true));
    for (field, total) in [
        ("tokens", "83"),
        ("period_tokens", "80"),
        ("input", "55"),
        ("output", "19"),
        ("cached", "6"),
    ] {
        assert_eq!(account.str_at(field), Some(total));
    }
    let daily = usage_detail(&account, "daily");
    assert_eq!(daily.len(), 2);
    assert_eq!(daily[0].str_at("tokens"), Some("40"));
    assert_eq!(daily[0].bool_at("complete"), Some(false));
    assert_eq!(daily[1].str_at("tokens"), Some("40"));
    let models = usage_detail(&account, "models");
    assert_eq!(models.len(), 2);
    assert_eq!(models[1].str_at("name"), Some("shared"));
    assert_eq!(models[1].str_at("tokens"), Some("40"));
    let costs = usage_detail(&account, "costs");
    assert_eq!(costs[0].str_at("amount"), Some("0.50"));
    assert_eq!(costs[0].str_at("amount_min"), Some("0.38"));
    assert_eq!(usage_detail(&costs[1], "unpriced_models").len(), 2);
}

#[test]
fn quota_boundary_rounds_cost_after_merging_subject_aliases() {
    let mut combined = super::pricing::Cost::default();
    let rows = ["first-email", "second-email"]
        .into_iter()
        .map(|id| {
            let mut cost = super::pricing::Cost::default();
            cost.record("claude-haiku-4-5", 4_000, 0, 0, 0, 0);
            combined.merge(&cost);
            let row = Json::object([("id", id.into()), ("costs", cost.report())]);
            assert_eq!(
                usage_detail(&row, "costs")[0].str_at("amount"),
                Some("0.00")
            );
            row
        })
        .collect();
    let report = Json::object([("rows", Json::Array(rows))]);
    let cached = Json::parse_bytes(&report.to_bytes().unwrap()).unwrap();
    let projected = crate::service::project_usage_report(&cached);
    let mut rows = usage_detail(&projected, "rows").to_vec();
    let aliases = Json::parse(r#"{"first-email":"subject","second-email":"subject"}"#).unwrap();
    let mut account = Json::object([("id", "subject".into())]);
    merge_account_usage(&mut account, &mut rows, Some(&aliases));
    assert!(rows.is_empty());
    let cost = &usage_detail(&account, "costs")[0];
    assert_eq!(cost.str_at("amount"), Some("0.01"));
    assert_eq!(cost.str_at("amount_min"), Some("0.01"));
    assert_eq!(account.get("costs"), Some(&combined.report()));
}

#[test]
#[ignore = "requires explicit local fixture roots"]
fn inspect_local_sources() {
    let home = PathBuf::from(std::env::var_os("NX_TEST_HOME").unwrap());
    let data = PathBuf::from(std::env::var_os("NX_TEST_DATA").unwrap());
    let mut report = scan(
        vec![
            (
                "antigravity",
                home.join("AppData/Roaming/orca/agy-sessions"),
            ),
            ("antigravity", home.join(".gemini/antigravity/brain")),
            ("dsh", home.join(".dsh/sessions")),
        ],
        "1970-01-01",
        "2099-12-31",
    );
    enrich(&mut report, &data);
    for agent in ["antigravity", "dsh"] {
        let count = report
            .get("rows")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r.str_at("platform") == Some(agent))
            .count();
        eprintln!(
            "{agent} accounts={count} tokens={:?}",
            report.get_path(&["stats", agent, "tokens"])
        );
        assert!(count > 0 && report.get_path(&["stats", agent]).is_some());
        for row in report.get("rows").unwrap().as_array().unwrap() {
            for key in ["daily", "costs", "models"] {
                assert!(
                    row.get(key).and_then(Json::as_array).is_some(),
                    "{agent} missing {key}"
                )
            }
        }
    }
}

fn timestamp(s: &str) -> Option<i64> {
    if !s.is_ascii() || s.len() < 20 {
        return None;
    }
    let n = |a, b| s.get(a..b)?.parse::<i64>().ok();
    let (mut y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let offset = if s.ends_with('Z') {
        0
    } else {
        let k = s.len() - 6;
        let sign = match s.as_bytes()[k] {
            b'-' => -1,
            b'+' => 1,
            _ => return None,
        };
        sign * (n(k + 1, k + 3)? * 3600 + n(k + 4, k + 6)? * 60)
    };
    y -= i64::from(m <= 2);
    let era = y.div_euclid(400);
    let year = y.rem_euclid(400);
    let days =
        era * 146097 + year * 365 + year / 4 - year / 100 + (153 * ((m + 9) % 12) + 2) / 5 + d
            - 1
            - 719468;
    Some(days * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)? - offset)
}
#[test]
fn timestamp_respects_offset() {
    assert_eq!(timestamp("1970-01-01T08:00:00+08:00"), Some(0));
    assert_eq!(
        timestamp("2026-12-22T00:01:00+08:00"),
        timestamp("2026-12-21T16:01:00.001Z")
    );
}

#[test]
#[ignore = "requires local summary fixtures"]
fn inspect_cached_usage() {
    let data = PathBuf::from(std::env::var_os("NX_TEST_DATA").unwrap());
    for days in [7, 30, 180, 20000] {
        let mut report = cached(&data, days);
        enrich(&mut report, &data);
        let rows = report.get("rows").unwrap().as_array().unwrap();
        let groups = rows
            .iter()
            .filter(|r| {
                r.get_path(&["quota", "groups"])
                    .and_then(Json::as_array)
                    .is_some_and(|a| !a.is_empty())
            })
            .count();
        eprintln!("period={days} rows={} quotas={groups}", rows.len());
        assert!(groups >= 1 && report.get_path(&["stats", "codex", "input"]).is_some());
        assert!(report.get("device_usage").is_some());
        assert!(rows
            .iter()
            .any(|r| r.str_at("platform") == Some("dsh") && r.get("wallets").is_some()));
    }
}

#[test]
fn item210_file_stamp_reads_at_most_eight_kib() {
    struct CountedFile {
        data: io::Cursor<Vec<u8>>,
        bytes_read: usize,
    }

    impl Read for CountedFile {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            let count = self.data.read(output)?;
            self.bytes_read += count;
            Ok(count)
        }
    }

    impl Seek for CountedFile {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.data.seek(position)
        }
    }

    for size in [0, 4096, 8192, 8193, 2 << 20, 4 << 20] {
        let mut source = CountedFile {
            data: io::Cursor::new(vec![0; size]),
            bytes_read: 0,
        };
        FileStamp::sample_digest(&mut source, size as u64).unwrap();
        assert_eq!(source.bytes_read, size.min(8192), "source size: {size}");
    }
}

#[test]
#[cfg(any(windows, unix))]
fn item210_cache_reloads_replaced_logs_with_unchanged_samples_and_mtime() {
    let root = std::env::temp_dir().join(format!("nx-replaced-{}", nx_vault::random_hex(8)));
    let mut cache = ScanCache::default();
    for (agent, name, entry) in [
        (
            "codex",
            "rollout-replaced.jsonl",
            r#"{"timestamp":"2026-12-20T12:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":TOKENS},"last_token_usage":{"total_tokens":TOKENS,"input_tokens":TOKENS}}}}"#,
        ),
        (
            "gemini",
            "chats/session-replaced.json",
            r#"{"type":"gemini","timestamp":"2026-12-20T12:00:00Z","tokens":{"input":TOKENS,"output":0}}"#,
        ),
    ] {
        let dir = root.join(agent);
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let write = |path: &Path, tokens: &str| {
            let offset = 64 * 1024;
            let entry = entry.replace("TOKENS", tokens);
            let mut bytes = vec![b' '; 512 * 1024];
            bytes[offset..offset + entry.len()].copy_from_slice(entry.as_bytes());
            fs::write(path, bytes).unwrap();
        };
        let mut total = || {
            scan_cached(
                vec![(agent, dir.clone())],
                "2026-12-01",
                "2026-12-31",
                &mut cache,
            )
            .get_path(&["stats", agent, "tokens"])
            .and_then(Json::as_str)
            .unwrap()
            .to_owned()
        };

        write(&path, "5");
        let before = FileStamp::read(&mut fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(total(), "5", "{agent}");
        let replacement = dir.join("replacement.tmp");
        write(&replacement, "9");
        fs::OpenOptions::new()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(before.modified)
            .unwrap();
        fs::rename(&replacement, &path).unwrap();

        let after = FileStamp::read(&mut fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(before.size, after.size);
        assert_eq!(before.modified, after.modified);
        assert_eq!(before.digest, after.digest);
        assert_eq!(total(), "9", "{agent}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn item210_log_cache_reuses_unchanged_files_and_replaces_changed_contributions() {
    let dir = std::env::temp_dir().join(format!("nx-item210-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let first = dir.join("rollout-first.jsonl");
    let second = dir.join("rollout-second.jsonl");
    let write = |path: &Path, day: u8, tokens: u32| {
        fs::write(path, format!(
            r#"{{"timestamp":"2026-12-{day}T12:00:00Z","payload":{{"type":"token_count","info":{{"total_token_usage":{{"total_tokens":{tokens}}},"last_token_usage":{{"total_tokens":{tokens},"input_tokens":{tokens}}}}}}}}}"#
        )).unwrap();
    };
    write(&first, 20, 5);
    write(&second, 21, 8);
    let roots = vec![("codex", dir.clone())];
    let total = |report: Json| {
        report
            .get_path(&["stats", "codex", "tokens"])
            .and_then(Json::as_str)
            .unwrap()
            .to_owned()
    };
    let mut cache = ScanCache::default();
    assert_eq!(
        total(scan_cached(
            roots.clone(),
            "2026-12-01",
            "2026-12-31",
            &mut cache
        )),
        "13"
    );
    let key = ("codex", first);
    let unchanged = cache.logs[&key].1.events.as_ptr();
    assert_eq!(
        total(scan_cached(
            roots.clone(),
            "2026-12-21",
            "2026-12-31",
            &mut cache
        )),
        "8"
    );
    assert_eq!(cache.logs[&key].1.events.as_ptr(), unchanged);
    let metadata = fs::metadata(&second).unwrap();
    write(&second, 21, 9);
    fs::OpenOptions::new()
        .write(true)
        .open(&second)
        .unwrap()
        .set_modified(metadata.modified().unwrap())
        .unwrap();
    assert_eq!(fs::metadata(&second).unwrap().len(), metadata.len());
    assert_eq!(
        fs::metadata(&second).unwrap().modified().unwrap(),
        metadata.modified().unwrap()
    );
    assert_eq!(
        total(scan_cached(roots, "2026-12-01", "2026-12-31", &mut cache)),
        "14"
    );
    assert_eq!(cache.logs[&key].1.events.as_ptr(), unchanged);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mobile_ledger_uses_deduplicated_logs_before_period_filtering() {
    use crate::service::mobile_ledger::History;
    let dir = std::env::temp_dir().join(format!("nx-ledger-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let raw = r#"{"type":"session_meta","payload":{"user_id":"private-user","account_id":"private-workspace"}}
{"type":"turn_context","payload":{"model":"deepseek-v4-pro"}}
{"timestamp":"2026-12-23T16:10:00Z","payload":{"type":"token_count","prompt":"private-prompt","info":{"total_token_usage":{"total_tokens":112},"last_token_usage":{"total_tokens":112,"input_tokens":110,"cached_input_tokens":10,"output_tokens":2,"market":"cn","tier":"peak","scope_id":"private-scope","funding":"api"}}}}"#;
    fs::write(dir.join("rollout-no-zone.jsonl"),r#"{"timestamp":"2026-12-24T01:00:00","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":1},"last_token_usage":{"total_tokens":1,"input_tokens":1}}}}"#).unwrap();
    for name in ["rollout-first.jsonl", "rollout-copy.jsonl"] {
        fs::write(dir.join(name), raw).unwrap();
    }
    let mut cache = ScanCache::default();
    scan_cached(
        vec![("codex", dir.clone())],
        "2026-01-01",
        "2026-01-02",
        &mut cache,
    );
    fs::remove_dir_all(dir).unwrap();
    let q=Json::parse(r#"{"schema":1,"start":"2026-12-24","endExcl":"2026-12-25","zone":"Asia/Shanghai","cursor":null,"page":null,"limit":100}"#).unwrap();
    let response = History::default().query(&[1; 32], "device", &q, 1798042200, || {
        Some(Arc::new(cache.usage))
    });
    assert_eq!(response.code, 200);
    assert!(!std::str::from_utf8(&response.body)
        .unwrap()
        .contains("private-"));
    let page = Json::parse_bytes(&response.body).unwrap();
    assert_eq!(
        page.get("missingDays").unwrap().as_array().unwrap()[0].as_str(),
        Some("2026-12-24")
    );
    let rows = page.get("rows").unwrap().as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].str_at("observed"), Some("112"));
    assert_eq!(rows[0].str_at("equivalent"), Some("0.000957"));
    assert_eq!(rows[0].str_at("funding"), Some("api"));
    assert_eq!(rows[0].str_at("market"), Some("cn"));
}

#[cfg(windows)]
#[test]
fn mobile_ledger_locked_file_keeps_last_complete_scan_until_retry() {
    use crate::service::mobile_ledger::History;
    use std::{
        os::windows::fs::OpenOptionsExt,
        time::{Duration, Instant},
    };
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let temp =
        Temp(std::env::temp_dir().join(format!("nx-ledger-lock-{}", nx_vault::random_hex(8))));
    let store = Store::new(&temp.0, temp.0.join("home")).unwrap();
    let dir = store.codex_home().join("sessions");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(store.data_dir()).unwrap();
    let file = dir.join("rollout-first.jsonl");
    let write = |tokens: i64| {
        fs::write(&file,format!(r#"{{"timestamp":"2026-12-24T01:00:00Z","payload":{{"type":"token_count","info":{{"total_token_usage":{{"total_tokens":{tokens}}},"last_token_usage":{{"total_tokens":{tokens},"input_tokens":{tokens}}}}}}}}}"#)).unwrap()
    };
    let scan = |cache: &mut Cache, now: i64| {
        cache.start_scan(&store, 30, now, Some(temp.0.clone()));
        let end = Instant::now() + Duration::from_secs(10);
        while cache.work.is_some() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
            cache.drain(now);
        }
    };
    let mut history = History::default();
    let mut q=Json::parse(r#"{"schema":1,"start":"2026-12-24","endExcl":"2026-12-25","zone":"Asia/Shanghai","cursor":null,"page":null,"limit":100}"#).unwrap();
    let mut pull = |cache: &Cache, q: &Json, now: i64| {
        history.query(&[1; 32], "device", q, now as u64, || cache.usage.clone())
    };
    let mut cache = Cache::default();
    let now = 1798074000;
    write(10);
    scan(&mut cache, now);
    let first = Json::parse_bytes(&pull(&cache, &q, now).body).unwrap();
    assert_eq!(first.get("rows").unwrap().as_array().unwrap().len(), 1);
    q.set("cursor", first.get("cursor").unwrap().clone());
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&file)
        .unwrap();
    scan(&mut cache, now + 31);
    let held = Json::parse_bytes(&pull(&cache, &q, now + 31).body).unwrap();
    assert!(held
        .get("removedKeys")
        .unwrap()
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(held.int_at("asOfMs"), first.int_at("asOfMs"));
    let mut cold = Cache::default();
    scan(&mut cold, now + 31);
    q.set("cursor", Json::Null);
    assert_eq!(pull(&cold, &q, now + 31).code, 503);
    drop(lock);
    write(23);
    scan(&mut cache, now + 62);
    q.set("cursor", held.get("cursor").unwrap().clone());
    let recovered = Json::parse_bytes(&pull(&cache, &q, now + 62).body).unwrap();
    assert_eq!(
        recovered.get("rows").unwrap().as_array().unwrap()[0].str_at("observed"),
        Some("23")
    );
    assert!(recovered.int_at("asOfMs") > held.int_at("asOfMs"));
    assert!(recovered
        .get("removedKeys")
        .unwrap()
        .as_array()
        .unwrap()
        .is_empty());

    // A failure in a different adapter must block the whole batch too.
    let chats = temp.0.join(".gemini/tmp/project/chats");
    fs::create_dir_all(&chats).unwrap();
    let other = chats.join("session-test.json");
    fs::write(&other, r#"{"messages":[]}"#).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&other)
        .unwrap();
    scan(&mut cache, now + 90);
    assert_eq!(cache.usage.as_ref().unwrap().captured, now + 62);
    drop(lock);

    // An unambiguous deletion in a later successful enumeration still syncs.
    fs::remove_file(&file).unwrap();
    scan(&mut cache, now + 93);
    q.set("cursor", recovered.get("cursor").unwrap().clone());
    let deleted = Json::parse_bytes(&pull(&cache, &q, now + 93).body).unwrap();
    let removed = deleted.get("removedKeys").unwrap().as_array().unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(
        removed[0].as_str(),
        first.get("rows").unwrap().as_array().unwrap()[0].str_at("rowKey")
    );
}
