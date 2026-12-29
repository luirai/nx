use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
#[derive(Clone, Copy)]
pub(crate) enum ResumeDelay {
    CandidateMismatch,
    MissingInput,
}

#[derive(Clone, Debug)]
pub(crate) struct SwitchTiming {
    id: String,
    path: PathBuf,
    started: Instant,
}

impl SwitchTiming {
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
    pub(crate) fn manual_trigger(&self) {
        use nx_vault::json::Json;
        self.append(
            Json::object([
                ("id", self.id.as_str().into()),
                ("stage", "transaction_requested".into()),
                ("trigger", "manual".into()),
                ("utc_ms", Json::Int(utc_ms(SystemTime::now()) as i64)),
            ])
            .to_compact()
            .ok(),
        );
    }

    #[cfg(windows)]
    pub(crate) fn automatic_source(&self, balance: bool, source: &nx_vault::quota::AccountQuota) {
        use nx_vault::json::Json;
        let remaining = |minutes| {
            source.quota_window(minutes).map_or(Json::Null, |w| {
                Json::Int((100.0 - w.used).clamp(0.0, 100.0).round() as i64)
            })
        };
        self.append(
            Json::object([
                ("id", self.id.as_str().into()),
                ("stage", "source_checked".into()),
                (
                    "trigger",
                    Json::from(if balance { "pro_balance" } else { "exhausted" }),
                ),
                ("five_remaining", remaining(300.0)),
                ("week_remaining", remaining(10080.0)),
                ("utc_ms", Json::Int(utc_ms(SystemTime::now()) as i64)),
            ])
            .to_compact()
            .ok(),
        );
    }

    #[cfg(windows)]
    pub(crate) fn candidate_selected(&self, candidates: Vec<nx_vault::json::Json>, pick_hit: bool) {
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
                ("pick_hit", pick_hit.into()),
                ("candidates", Json::Array(candidates)),
            ])
            .to_compact()
            .ok(),
        );
    }

    pub(crate) fn restart_failure(&self, reason: &'static str, started: Instant) {
        self.append(
            nx_vault::json::Json::object([
                ("id", self.id.as_str().into()),
                ("stage", "desktop_restart_failed".into()),
                ("reason", reason.into()),
                ("restart_ms", (started.elapsed().as_millis() as i64).into()),
                (
                    "elapsed_ms",
                    (self.started.elapsed().as_millis() as i64).into(),
                ),
                ("utc_ms", (utc_ms(SystemTime::now()) as i64).into()),
            ])
            .to_compact()
            .ok(),
        );
    }

    pub(crate) fn failure(
        &self,
        operation_id: &str,
        failure: &crate::account_switch::SwitchFailure,
    ) {
        for stage in ["switch_failed", "switch_rolled_back"] {
            if stage == "switch_rolled_back"
                && (!failure.rollback_complete || failure.rollback_order.is_empty())
            {
                break;
            }
            self.append(
                nx_vault::json::Json::object([
                    ("id", self.id.as_str().into()),
                    ("stage", stage.into()),
                    ("operation_id", operation_id.into()),
                    ("code", failure.code.into()),
                    ("recovery_needed", failure.recovery_needed.into()),
                    ("rollback_complete", failure.rollback_complete.into()),
                    (
                        "elapsed_ms",
                        (self.started.elapsed().as_millis() as i64).into(),
                    ),
                    ("utc_ms", (utc_ms(SystemTime::now()) as i64).into()),
                ])
                .to_compact()
                .ok(),
            );
        }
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
    pub(crate) fn pipe_delay(
        dir: &std::path::Path,
        reason: &'static str,
        started: Instant,
        fence_ms: i64,
    ) {
        use nx_vault::json::Json;
        let now = utc_ms(SystemTime::now()) as i64;
        let log = Self {
            id: "desktop".into(),
            path: dir.join("switch-timing.jsonl"),
            started,
        };
        log.append(
            Json::object([
                ("id", "desktop".into()),
                ("stage", "desktop_pipe_unavailable".into()),
                ("reason", reason.into()),
                ("utc_ms", Json::Int(now)),
                (
                    "elapsed_ms",
                    Json::Int(started.elapsed().as_millis() as i64),
                ),
                (
                    "since_commit_ms",
                    Json::Int(now.saturating_sub(fence_ms).max(0)),
                ),
            ])
            .to_compact()
            .ok(),
        );
    }

    #[cfg(windows)]
    pub(crate) fn resume_delay(dir: &std::path::Path, reason: ResumeDelay, since: i64, now: i64) {
        let stage = match reason {
            ResumeDelay::CandidateMismatch => "desktop_candidate_mismatch",
            ResumeDelay::MissingInput => "desktop_input_pending",
        };
        let log = Self {
            id: "desktop".into(),
            path: dir.join("switch-timing.jsonl"),
            started: Instant::now(),
        };
        log.write(
            stage,
            utc_ms(SystemTime::now()),
            Some(now.saturating_sub(since).max(0).saturating_mul(1000)),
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

    pub(crate) fn desktop_stage(&self, mut event: nx_vault::json::Json) {
        event.set("utc_ms", (utc_ms(SystemTime::now()) as i64).into());
        self.append(event.to_compact().ok());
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
