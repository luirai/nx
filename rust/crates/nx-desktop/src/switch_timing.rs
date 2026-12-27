use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug)]
pub(crate) struct SwitchTiming {
    id: String,
    path: PathBuf,
    started: Instant,
}

impl SwitchTiming {
    #[cfg(windows)]
    pub(crate) fn new(dir: &std::path::Path) -> Self {
        Self {
            id: nx_vault::random_hex(16),
            path: dir.join("switch-timing.jsonl"),
            started: Instant::now(),
        }
    }

    pub(crate) fn mark(&self, stage: &'static str) {
        self.at(stage, Instant::now(), utc_ms(SystemTime::now()));
    }

    #[cfg(windows)]
    pub(crate) fn candidate_selected(
        &self,
        candidates: Vec<nx_vault::json::Json>,
        invalid_pick: Option<&'static str>,
        selection: &'static str,
    ) {
        use nx_vault::json::Json;
        self.append(
            Json::object([
                ("id", self.id.as_str().into()),
                ("stage", "candidate_selected".into()),
                ("utc_ms", Json::Int(utc_ms(SystemTime::now()) as i64)),
                (
                    "elapsed_ms",
                    Json::Int(self.started.elapsed().as_millis() as i64),
                ),
                ("rule", nx_vault::quota::RELAY_RANK_RULE.into()),
                (
                    "manual_pick_invalid",
                    invalid_pick.map_or(Json::Null, Json::from),
                ),
                ("selection", selection.into()),
                ("candidates", Json::Array(candidates)),
            ])
            .to_compact()
            .ok(),
        );
    }

    pub(crate) fn link_operation(&self, operation_id: &str) {
        self.append(
            nx_vault::json::Json::object([
                ("id", self.id.as_str().into()),
                ("stage", "operation_link".into()),
                ("operation_id", operation_id.into()),
                ("utc_ms", (utc_ms(SystemTime::now()) as i64).into()),
                (
                    "elapsed_ms",
                    (self.started.elapsed().as_millis() as i64).into(),
                ),
            ])
            .to_compact()
            .ok(),
        );
    }

    #[cfg(windows)]
    pub(crate) fn target_started(dir: &std::path::Path, operation_id: &str, started_at: i64) {
        let log = Self {
            id: operation_id.to_owned(),
            path: dir.join("switch-timing.jsonl"),
            started: Instant::now(),
        };
        log.external(
            "desktop_target_started",
            u128::try_from(started_at).unwrap_or(0) * 1000,
        );
    }

    #[cfg(windows)]
    pub(crate) fn external(&self, stage: &'static str, utc_ms: u128) {
        self.write(stage, utc_ms, None);
    }

    pub(crate) fn at(&self, stage: &'static str, at: Instant, utc_ms: u128) {
        let elapsed_ms = if at < self.started {
            -(self.started.duration_since(at).as_millis() as i64)
        } else {
            at.duration_since(self.started).as_millis() as i64
        };
        self.write(stage, utc_ms, Some(elapsed_ms));
    }

    fn write(&self, stage: &'static str, utc_ms: u128, elapsed_ms: Option<i64>) {
        use nx_vault::json::Json;
        self.append(
            Json::object([
                ("id", self.id.as_str().into()),
                ("stage", stage.into()),
                ("utc_ms", Json::Int(utc_ms as i64)),
                ("elapsed_ms", elapsed_ms.map_or(Json::Null, Json::Int)),
            ])
            .to_compact()
            .ok(),
        );
    }

    fn append(&self, line: Option<String>) {
        let Some(mut line) = line else { return };
        if self.id.is_empty() || nx_vault::atomic::assert_safe_path(&self.path).is_err() {
            return;
        }
        line.push('\n');
        if let Ok(mut file) = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

pub(crate) fn utc_ms(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
