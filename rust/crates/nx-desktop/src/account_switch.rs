//! Unified atomic account switch, workspace migration and crash recovery.
//!
//! Every account entry point (manual switch, relay and automatic switching)
//! runs through one transaction. The transaction is serialized by the
//! credential store lock, keeps encrypted recovery evidence, preserves the
//! original bytes and timestamps on rollback, and only commits a continuation
//! `SwitchFact` after the live credential, workspace and desktop state have
//! all been verified.

#![allow(clippy::result_large_err)]

use crate::ports::{Clock, DesktopExitCheck, ProcessPort};
use crate::vault_store::{secure_private_path, Store};
use nx_continuation::store::ContinuationStore;
use nx_continuation::switch::{apply_commit, CommitInput};
use nx_vault::atomic::assert_safe_path;
use nx_vault::credential::{
    credential_facts, decode_credential_bytes, read_credential_bytes, write_credential_bytes,
};
use nx_vault::json::Json;
use nx_vault::sha256::digest_hex;
use std::collections::BTreeMap;
use std::fs::{self, FileTimes, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SWITCH_JOURNAL_FILE: &str = "switch-journal.json";
pub const WORKSPACE_RECOVERY_FILE: &str = "desktop-workspace-recovery.json";
pub const AUTH_RECOVERY_PREFIX: &str = "auth-recovery-";
pub const DEFAULT_DESKTOP_WAIT_MS: u64 = 25_000;
const DESKTOP_WINDOW_GRACE_MS: u64 = 15_000;
pub const DEFAULT_DESKTOP_STOP_MS: u64 = 12_000;
pub const WORKSPACE_STATE_FILE: &str = ".codex-global-state.json";

type WorkspaceUpdate = (Vec<u8>, Vec<u8>);

const JOURNAL_VERSION: i64 = 1;
const MISSING_AUTH_ORIGIN: &str = "missing";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchKind {
    Manual,
    Relay,
    Auto,
    AutoLimit,
    Park,
}

impl SwitchKind {
    pub fn source(self) -> &'static str {
        match self {
            Self::Manual | Self::Park => "manual",
            Self::Relay => "relay",
            Self::Auto => "auto",
            Self::AutoLimit => "auto-limit",
        }
    }

    fn user_requested(self) -> bool {
        matches!(self, Self::Manual | Self::Relay)
    }

    pub fn is_automatic(self) -> bool {
        matches!(self, Self::Auto | Self::AutoLimit)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoPreconditions {
    pub from: String,
    pub expected_auth_sha: String,
    pub expected_target_sha: String,
    pub quota_valid_until: i64,
}

#[derive(Debug, Clone)]
pub struct SwitchRequest {
    pub kind: SwitchKind,
    pub target: Option<String>,
    pub automatic: Option<AutoPreconditions>,
    pub operation_id: Option<String>,
    pub events: Option<Vec<Json>>,
    pub source_events: Option<Vec<Json>>,
    pub balance: bool,
    pub task_continuation: bool,
    pub desktop_wait_ms: u64,
    pub continuation_dir: Option<PathBuf>,
    pub(crate) zero_turns: Vec<Json>,
    pub(crate) expected_current: Option<String>,
    pub(crate) preflight_expiry: Option<std::time::Instant>,
    pub(crate) timing: Option<crate::switch_timing::SwitchTiming>,
    pub(crate) cli_processes: Option<std::sync::Arc<crate::codex_cli_resume::CliProcesses>>,
}

impl SwitchRequest {
    fn live_handoff(&self) -> bool {
        cfg!(windows)
            && self.kind == SwitchKind::Auto
            && self.task_continuation
            && self.automatic.is_some()
            && !self.zero_turns.is_empty()
    }

    fn mark_timing(&self, stage: &'static str) {
        if let Some(timing) = &self.timing {
            timing.mark(stage);
        }
    }

    pub fn manual(email: &str) -> Self {
        Self {
            kind: SwitchKind::Manual,
            target: Some(email.to_owned()),
            source_events: Some(Vec::new()),
            task_continuation: true,
            ..Self::park()
        }
    }

    pub fn relay(email: &str) -> Self {
        let mut request = Self::manual(email);
        request.kind = SwitchKind::Relay;
        request
    }

    pub fn automatic(
        kind: SwitchKind,
        from: &str,
        target: &str,
        expected_auth_sha: &str,
        expected_target_sha: &str,
        quota_valid_until: i64,
    ) -> Self {
        Self {
            kind,
            automatic: Some(AutoPreconditions {
                from: from.to_owned(),
                expected_auth_sha: expected_auth_sha.to_owned(),
                expected_target_sha: expected_target_sha.to_owned(),
                quota_valid_until,
            }),
            events: Some(Vec::new()),
            ..Self::manual(target)
        }
    }

    pub fn auto(
        from: &str,
        target: &str,
        expected_auth_sha: &str,
        expected_target_sha: &str,
        quota_valid_until: i64,
    ) -> Self {
        Self::automatic(
            SwitchKind::Auto,
            from,
            target,
            expected_auth_sha,
            expected_target_sha,
            quota_valid_until,
        )
    }

    pub fn auto_limit(
        from: &str,
        target: &str,
        expected_auth_sha: &str,
        expected_target_sha: &str,
        quota_valid_until: i64,
    ) -> Self {
        Self::automatic(
            SwitchKind::AutoLimit,
            from,
            target,
            expected_auth_sha,
            expected_target_sha,
            quota_valid_until,
        )
    }

    pub fn park() -> Self {
        Self {
            kind: SwitchKind::Park,
            target: None,
            automatic: None,
            operation_id: None,
            events: None,
            source_events: None,
            balance: false,
            task_continuation: false,
            desktop_wait_ms: DEFAULT_DESKTOP_WAIT_MS,
            continuation_dir: None,
            timing: None,
            cli_processes: None,
            zero_turns: Vec::new(),
            expected_current: None,
            preflight_expiry: None,
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn balance_and_zero_require_the_same_live_handoff_preconditions() {
    for balance in [false, true] {
        let mut request = SwitchRequest::auto("from", "to", "source", "target", 100);
        request.balance = balance;
        assert!(!request.live_handoff());
        request
            .zero_turns
            .push(Json::object([("turn_id", "active".into())]));
        assert!(request.live_handoff());
        request.task_continuation = false;
        assert!(!request.live_handoff());
    }
}

#[derive(Debug, Clone, Default)]
pub struct SwitchOutcome {
    pub committed: bool,
    pub already_current: bool,
    pub source: String,
    pub operation_id: Option<String>,
    pub origin: Option<String>,
    pub target: Option<String>,
    pub origin_auth_sha: Option<String>,
    pub target_auth_sha: Option<String>,
    pub commit_fence: Option<i64>,
    pub workspace_migrated: bool,
    pub desktop_was_running: bool,
    pub desktop_restarted: bool,
    pub recovery_file: Option<PathBuf>,
    pub workspace_recovery_file: Option<PathBuf>,
    pub journal_path: PathBuf,
    pub fact: Option<nx_continuation::SwitchFact>,
}

#[derive(Debug, Clone)]
pub struct SwitchFailure {
    pub code: &'static str,
    pub message: String,
    pub recovery_needed: bool,
    pub rollback_complete: bool,
    pub rollback_order: Vec<&'static str>,
    pub recovery_file: Option<PathBuf>,
    pub workspace_recovery_file: Option<PathBuf>,
    pub journal_path: Option<PathBuf>,
}

impl SwitchFailure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            recovery_needed: false,
            rollback_complete: true,
            rollback_order: Vec::new(),
            recovery_file: None,
            workspace_recovery_file: None,
            journal_path: None,
        }
    }

    pub fn to_json(&self) -> Json {
        Json::object([
            ("ok", Json::Bool(false)),
            ("error", Json::from(self.message.clone())),
            ("code", Json::from(self.code)),
            ("recovery_needed", Json::Bool(self.recovery_needed)),
            ("rollback_complete", Json::Bool(self.rollback_complete)),
            (
                "rollback_order",
                Json::Array(
                    self.rollback_order
                        .iter()
                        .map(|item| Json::from(*item))
                        .collect(),
                ),
            ),
        ])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialIdentity {
    pub email: String,
    pub account_id: String,
    pub subject: Option<String>,
    pub user_id: Option<String>,
    pub renderer_owner: Option<String>,
    pub account_key: String,
}

fn valid_email(email: &str) -> bool {
    let mut parts = email.split('@');
    let Some(local) = parts.next() else {
        return false;
    };
    let Some(domain) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || local.is_empty() || domain.is_empty() {
        return false;
    }
    let local_ok = local
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'));
    let domain_ok = domain
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'));
    local_ok && domain_ok
}

fn string_at(value: &Json, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Json::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Parse one plaintext credential document into its exact account identity.
pub fn credential_identity(raw_plaintext: &[u8]) -> Result<CredentialIdentity, String> {
    let plain = decode_credential_bytes(raw_plaintext)
        .map_err(|_| "Invalid credential document".to_owned())?;
    let document =
        Json::parse_bytes(&plain).map_err(|_| "Invalid credential document".to_owned())?;
    let data = match &document {
        Json::Object(_) => document.clone(),
        _ => return Err("Invalid credential document".to_owned()),
    };
    let id_token = data
        .get_path(&["tokens", "id_token"])
        .and_then(Json::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "id_token missing; no changes made".to_owned())?;
    let mut pieces = id_token.split('.');
    let _header = pieces.next();
    let payload = pieces
        .next()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "invalid credential format".to_owned())?;
    let decoded = nx_vault::base64::decode_url(payload)
        .map_err(|_| "invalid credential format".to_owned())?;
    let claim = Json::parse_bytes(&decoded).map_err(|_| "invalid credential format".to_owned())?;
    let email = string_at(&claim, "email").ok_or_else(|| "unsafe or missing email".to_owned())?;
    if !valid_email(&email) {
        return Err("unsafe or missing email".to_owned());
    }
    let auth = claim.get("https://api.openai.com/auth");
    let account_id = data
        .get_path(&["tokens", "account_id"])
        .and_then(Json::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            data.get("account_id")
                .and_then(Json::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            auth.and_then(|value| {
                value
                    .get("chatgpt_account_id")
                    .and_then(Json::as_str)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            })
        })
        .ok_or_else(|| "account id missing".to_owned())?;
    let user_id = auth.and_then(|value| {
        string_at(value, "chatgpt_user_id").or_else(|| string_at(value, "user_id"))
    });
    let renderer_owner = user_id.as_ref().map(|user| {
        let array = Json::Array(vec![Json::from(user), Json::from(&account_id)]);
        digest_hex(
            array
                .to_compact()
                .unwrap_or_else(|_| "[]".to_owned())
                .as_bytes(),
        )
    });
    let facts = nx_vault::credential::parse_credential(&plain)
        .ok_or_else(|| "Invalid credential document".to_owned())?;
    let account_key = facts
        .account_key
        .ok_or_else(|| "account identity missing".to_owned())?;
    Ok(CredentialIdentity {
        email,
        account_id,
        subject: facts.subject,
        user_id,
        renderer_owner,
        account_key,
    })
}

fn raw_digest(bytes: &[u8]) -> String {
    digest_hex(bytes)
}

fn utf8_strip_bom(raw: &[u8]) -> Result<String, String> {
    let text = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    String::from_utf8(text.to_vec()).map_err(|_| "workspace document is not UTF-8".to_owned())
}

fn json_map(value: Option<&Json>) -> BTreeMap<String, Json> {
    let mut map = BTreeMap::new();
    if let Some(entries) = value.and_then(Json::as_object) {
        for (key, value) in entries {
            map.insert(key.clone(), value.clone());
        }
    }
    map
}

fn map_json<T: Clone + Into<Json>>(map: &BTreeMap<String, T>) -> Json {
    Json::Object(
        map.iter()
            .map(|(key, value)| (key.clone(), value.clone().into()))
            .collect(),
    )
}

fn json_compact(value: &Json) -> String {
    value.to_compact().unwrap_or_default()
}

fn project_roots(project: &Json) -> Option<Vec<String>> {
    let roots = project.get("rootPaths")?.as_array()?;
    if roots.is_empty() {
        return None;
    }
    let mut result = Vec::with_capacity(roots.len());
    for root in roots {
        let text = root.as_str()?;
        let bytes = text.as_bytes();
        let drive = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/');
        let extended = text.starts_with("\\\\?\\")
            && bytes.len() >= 7
            && bytes[4].is_ascii_alphabetic()
            && bytes[5] == b':'
            && bytes[6] == b'\\';
        if !drive && !extended {
            return None;
        }
        result.push(text.to_owned());
    }
    Some(result)
}

#[derive(Debug, Clone)]
struct LocalWorkspace {
    globals: Json,
    atoms: Json,
}

fn local_workspace(globals: &Json, atoms: &Json) -> Result<Option<LocalWorkspace>, String> {
    let g = json_map(Some(globals));
    let local = json_map(g.get("local-projects"));
    let mut projects: BTreeMap<String, Json> = BTreeMap::new();
    for (id, project) in &local {
        let Some(project_id) = project.get("id").and_then(Json::as_str) else {
            continue;
        };
        if project_id != id || project_roots(project).is_none() {
            continue;
        }
        projects.insert(id.clone(), project.clone());
    }
    if projects.is_empty() {
        return Ok(None);
    }
    let mut result = BTreeMap::new();
    result.insert("local-projects".to_owned(), map_json(&projects));
    let members = json_map(g.get("thread-project-membership-host-ids"));
    let original = json_map(g.get("thread-project-assignments"));
    let mut assignments: BTreeMap<String, Json> = BTreeMap::new();
    for (id, entry) in &original {
        let project_kind = entry.get("projectKind").and_then(Json::as_str);
        let project_id = entry.get("projectId").and_then(Json::as_str);
        let local_member = match members.get(id) {
            None => true,
            Some(value) => value.as_str() == Some("local"),
        };
        if project_kind == Some("local")
            && project_id.is_some_and(|value| projects.contains_key(value))
            && local_member
        {
            assignments.insert(id.clone(), entry.clone());
        }
    }
    result.insert(
        "thread-project-assignments".to_owned(),
        map_json(&assignments),
    );
    let mut memberships = BTreeMap::new();
    for id in assignments.keys() {
        memberships.insert(id.clone(), Json::from("local"));
    }
    result.insert(
        "thread-project-membership-host-ids".to_owned(),
        map_json(&memberships),
    );
    for key in ["project-order", "pinned-project-ids"] {
        if let Some(value) = g.get(key) {
            let filtered: Vec<Json> = value
                .as_array()
                .unwrap_or(&[])
                .iter()
                .filter(|item| item.as_str().is_some_and(|id| projects.contains_key(id)))
                .cloned()
                .collect();
            result.insert(key.to_owned(), Json::Array(filtered));
        }
    }
    if let Some(selected) = g.get("selected-project") {
        if selected.get("projectKind").and_then(Json::as_str) == Some("local")
            && selected
                .get("projectId")
                .and_then(Json::as_str)
                .is_some_and(|id| projects.contains_key(id))
        {
            result.insert("selected-project".to_owned(), selected.clone());
        }
    }
    for key in [
        "app-server-project-id-by-legacy-project-id-by-host",
        "app-server-projects-migration-by-host",
    ] {
        let hosts = json_map(g.get(key));
        let mut out = BTreeMap::new();
        for (host_key, host_value) in &hosts {
            if !host_key.starts_with("local:") {
                continue;
            }
            if key == "app-server-project-id-by-legacy-project-id-by-host" {
                let ids = json_map(Some(host_value));
                let kept: BTreeMap<String, Json> = ids
                    .into_iter()
                    .filter(|(id, _)| projects.contains_key(id))
                    .collect();
                out.insert(host_key.clone(), map_json(&kept));
            } else {
                let mut migration = json_map(Some(host_value));
                migration.insert("threadAssignmentsMigrated".to_owned(), Json::Bool(false));
                migration.insert(
                    "threadAssignmentsReadMigrated".to_owned(),
                    Json::Bool(false),
                );
                migration.insert(
                    "pendingThreadAssignmentIds".to_owned(),
                    Json::Array(assignments.keys().map(Json::from).collect()),
                );
                out.insert(host_key.clone(), map_json(&migration));
            }
        }
        result.insert(key.to_owned(), map_json(&out));
    }
    let a = json_map(Some(atoms));
    let mut atoms_out = BTreeMap::new();
    for id in projects.keys() {
        let key = format!("sidebar-project-expanded-v1-codex:{id}");
        if let Some(value) = a.get(&key) {
            atoms_out.insert(key, value.clone());
        }
    }
    if let Some(value) = a.get("flat-project-sidebar-preferences-v1") {
        atoms_out.insert(
            "flat-project-sidebar-preferences-v1".to_owned(),
            value.clone(),
        );
    }
    Ok(Some(LocalWorkspace {
        globals: map_json(&result),
        atoms: map_json(&atoms_out),
    }))
}

fn merge_workspace_map(
    destination: Option<&Json>,
    source: Option<&Json>,
    key: &str,
) -> Result<Json, String> {
    let mut dest = json_map(destination);
    let src = json_map(source);
    for (id, value) in src {
        if let std::collections::btree_map::Entry::Vacant(entry) = dest.entry(id.clone()) {
            entry.insert(value);
            continue;
        }
        if key == "local-projects" {
            let left = json_compact(
                dest.get(&id)
                    .and_then(|item| item.get("rootPaths"))
                    .unwrap_or(&Json::Null),
            );
            let right = json_compact(value.get("rootPaths").unwrap_or(&Json::Null));
            if left != right {
                return Err("Local project roots conflict; no workspace changes made".to_owned());
            }
        } else if key == "thread-project-assignments" {
            let existing = dest.get(&id).cloned().unwrap_or(Json::Null);
            let existing_kind = existing.get("projectKind").and_then(Json::as_str);
            let existing_project = existing.get("projectId").and_then(Json::as_str);
            let source_project = value.get("projectId").and_then(Json::as_str);
            if existing_kind != Some("local") || existing_project != source_project {
                return Err(
                    "Local task project assignments conflict; no workspace changes made".to_owned(),
                );
            }
        } else if key == "app-server-project-id-by-legacy-project-id-by-host" {
            let merged = merge_workspace_map(dest.get(&id), Some(&value), "project-id-map")?;
            dest.insert(id, merged);
        } else if key == "project-id-map" && json_compact(&dest[&id]) != json_compact(&value) {
            return Err(
                "Local server project identities conflict; no workspace changes made".to_owned(),
            );
        }
    }
    Ok(map_json(&dest))
}

fn workspace_project_identity(workspace: &LocalWorkspace) -> String {
    let projects = json_map(workspace.globals.get("local-projects"));
    let parts: Vec<String> = projects
        .iter()
        .map(|(id, project)| {
            Json::Array(vec![
                Json::from("project"),
                Json::from(id),
                project
                    .get("rootPaths")
                    .cloned()
                    .unwrap_or(Json::Array(Vec::new())),
            ])
            .to_compact()
            .unwrap_or_default()
        })
        .collect();
    parts.join("\n")
}

fn is_hex64(value: &Json) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() == 64
            && text
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn shared_workspace_update(document: &Json, target_owner: &str) -> Result<Option<Json>, String> {
    if !target_owner
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || target_owner.len() != 64
    {
        return Err("Desktop account identity unavailable; no workspace changes made".to_owned());
    }
    let mut doc = json_map(Some(document));
    let owner = doc.get("electron-renderer-content-owner").cloned();
    let owner_text = match &owner {
        None | Some(Json::Null) => None,
        Some(value) if is_hex64(value) => Some(value.as_str().unwrap_or("").to_owned()),
        Some(_) => {
            return Err(
                "Desktop account identity unavailable; no workspace changes made".to_owned(),
            )
        }
    };
    if let Some(owner) = &owner_text {
        let selected_key = format!("electron-owner-value:selected-project:{owner}");
        doc.insert(
            "selected-project".to_owned(),
            doc.get(&selected_key).cloned().unwrap_or(Json::Null),
        );
    } else {
        doc.insert("selected-project".to_owned(), Json::Null);
    }
    let doc_json = map_json(&doc);
    let source_atoms = owner_text
        .as_ref()
        .and_then(|owner| doc.get(&format!("electron-owner-atoms:{owner}")))
        .cloned()
        .unwrap_or_else(|| Json::Object(Vec::new()));
    let Some(source) = local_workspace(&doc_json, &source_atoms)? else {
        return Ok(None);
    };
    let migration_prefix = "electron-owner-value:app-server-projects-migration-by-host:";
    let source_migrations = owner_text
        .as_ref()
        .and_then(|owner| doc.get(&format!("{migration_prefix}{owner}")))
        .map(|value| json_map(Some(value)))
        .unwrap_or_default();
    let key = format!("{migration_prefix}{target_owner}");
    let mut migrations = json_map(doc.get(&key));
    let mut hosts: Vec<String> = migrations
        .keys()
        .chain(
            json_map(
                source
                    .globals
                    .get("app-server-project-id-by-legacy-project-id-by-host"),
            )
            .keys(),
        )
        .filter(|host| host.starts_with("local:"))
        .cloned()
        .collect();
    hosts.sort();
    hosts.dedup();
    let members = json_map(doc.get("thread-project-membership-host-ids"));
    let assignments = json_map(doc.get("thread-project-assignments"));
    let projectless: Vec<String> = doc
        .get("projectless-thread-ids")
        .and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .filter_map(Json::as_str)
        .filter(|id| {
            !assignments.contains_key(*id)
                && match members.get(*id) {
                    None => true,
                    Some(value) => value.as_str() == Some("local"),
                }
        })
        .map(str::to_owned)
        .collect();
    let source_assignments = json_map(source.globals.get("thread-project-assignments"));
    let mut thread_ids: Vec<String> = source_assignments.keys().cloned().collect();
    for id in projectless {
        if !thread_ids.contains(&id) {
            thread_ids.push(id);
        }
    }
    let mut changed = false;
    for host_key in hosts {
        let mut migration = json_map(migrations.get(&host_key));
        let mut ids_to_sync = thread_ids.clone();
        let source_migration = json_map(source_migrations.get(&host_key));
        if !migration.is_empty()
            && source_migration
                .get("threadAssignmentsReadMigrated")
                .and_then(Json::as_bool)
                == Some(true)
        {
            ids_to_sync = source_migration
                .get("pendingThreadAssignmentIds")
                .and_then(Json::as_array)
                .unwrap_or(&[])
                .iter()
                .filter_map(Json::as_str)
                .filter(|id| thread_ids.iter().any(|wanted| wanted == id))
                .map(str::to_owned)
                .collect();
        }
        if ids_to_sync.is_empty() {
            continue;
        }
        let existing_pending: Vec<String> = migration
            .get("pendingThreadAssignmentIds")
            .and_then(Json::as_array)
            .unwrap_or(&[])
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_owned)
            .collect();
        let old_pending: Vec<String> = {
            let mut values = existing_pending.clone();
            values.sort();
            values.dedup();
            values
        };
        let mut pending = existing_pending;
        pending.extend(ids_to_sync);
        pending.sort();
        pending.dedup();
        let old_json = Json::Array(old_pending.iter().map(Json::from).collect());
        let new_json = Json::Array(pending.iter().map(Json::from).collect());
        let migrated_false = migration
            .get("threadAssignmentsMigrated")
            .and_then(Json::as_bool)
            == Some(false);
        if !migrated_false || json_compact(&old_json) != json_compact(&new_json) {
            migration
                .entry("version".to_owned())
                .or_insert(Json::Int(1));
            migration
                .entry("projectsMigrated".to_owned())
                .or_insert(Json::Bool(false));
            migration
                .entry("threadAssignmentsReadMigrated".to_owned())
                .or_insert(Json::Bool(false));
            migration.insert("threadAssignmentsMigrated".to_owned(), Json::Bool(false));
            migration.insert(
                "pendingThreadAssignmentIds".to_owned(),
                Json::Array(pending.iter().map(Json::from).collect()),
            );
            migrations.insert(host_key, map_json(&migration));
            changed = true;
        }
    }
    if changed {
        doc.insert(key, map_json(&migrations));
    }
    let atom_key = format!("electron-owner-atoms:{target_owner}");
    let mut atoms = json_map(doc.get(&atom_key));
    let mut atoms_changed = false;
    for (atom, value) in json_map(Some(&source.atoms)) {
        if let std::collections::btree_map::Entry::Vacant(entry) = atoms.entry(atom) {
            entry.insert(value);
            atoms_changed = true;
        }
    }
    if atoms_changed {
        doc.insert(atom_key, map_json(&atoms));
        changed = true;
    }
    let selected_key = format!("electron-owner-value:selected-project:{target_owner}");
    if let std::collections::btree_map::Entry::Vacant(entry) = doc.entry(selected_key) {
        if let Some(selected) = source.globals.get("selected-project") {
            if selected.truthy() {
                entry.insert(selected.clone());
                changed = true;
            }
        }
    }
    if changed {
        Ok(Some(map_json(&doc)))
    } else {
        Ok(None)
    }
}

fn shared_workspace(document: &Json) -> bool {
    document.get("electron-renderer-content-owner").is_some()
        || document.as_object().is_some_and(|entries| {
            entries.iter().any(|(key, _)| {
                key.starts_with("electron-owner-value:") || key.starts_with("electron-owner-atoms:")
            })
        })
}
fn workspace_update(document: &Json, target_owner: &str) -> Result<Option<Json>, String> {
    if shared_workspace(document) {
        return shared_workspace_update(document, target_owner);
    }
    let scope = json_map(document.get("electron-account-renderer-state-v1"));
    if scope.is_empty() {
        return Ok(None);
    }
    if let Some(owner) = scope.get("owner") {
        if !matches!(owner, Json::Null) && !is_hex64(owner) {
            return Err("Unsupported desktop account state; no workspace changes made".to_owned());
        }
    }
    if !scope.contains_key("inactive") {
        return Err("Unsupported desktop account state; no workspace changes made".to_owned());
    }
    if target_owner.len() != 64
        || !target_owner
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err("Desktop account identity unavailable; no workspace changes made".to_owned());
    }
    let mut inactive = json_map(scope.get("inactive"));
    let mut doc = json_map(Some(document));
    let source_atoms = document
        .get("electron-persisted-atom-state")
        .cloned()
        .unwrap_or_else(|| Json::Object(Vec::new()));
    let mut source = local_workspace(document, &source_atoms)?;
    if source.is_none() {
        let mut candidates = Vec::new();
        for entry in inactive.values() {
            let globals = entry
                .get("globals")
                .cloned()
                .unwrap_or_else(|| Json::Object(Vec::new()));
            let atoms = entry
                .get("atoms")
                .cloned()
                .unwrap_or_else(|| Json::Object(Vec::new()));
            if let Some(found) = local_workspace(&globals, &atoms)? {
                candidates.push(found);
            }
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        let assignments_count = |workspace: &LocalWorkspace| {
            json_map(workspace.globals.get("thread-project-assignments")).len()
        };
        let mut best = candidates[0].clone();
        for candidate in candidates.iter().skip(1) {
            if assignments_count(candidate) > assignments_count(&best) {
                best = candidate.clone();
            }
        }
        let identity = workspace_project_identity(&best);
        for candidate in candidates.iter().skip(1) {
            if workspace_project_identity(candidate) != identity {
                return Err(
                    "Multiple inactive local project layouts; select the original account before switching"
                        .to_owned(),
                );
            }
        }
        let mut globals = json_map(best.globals.as_object().map(|_| &best.globals));
        for candidate in &candidates {
            for key in [
                "thread-project-assignments",
                "thread-project-membership-host-ids",
                "app-server-project-id-by-legacy-project-id-by-host",
            ] {
                let merged =
                    merge_workspace_map(globals.get(key), candidate.globals.get(key), key)?;
                globals.insert(key.to_owned(), merged);
            }
        }
        source = Some(LocalWorkspace {
            globals: map_json(&globals),
            atoms: best.atoms,
        });
    }
    let source = source.expect("source was established above");
    let active = scope.get("owner").and_then(Json::as_str) == Some(target_owner);
    let mut target_entry: BTreeMap<String, Json> = BTreeMap::new();
    let mut target_globals;
    let mut target_atoms;
    if active {
        target_globals = json_map(Some(document));
        target_atoms = json_map(document.get("electron-persisted-atom-state"));
    } else {
        let saved = inactive.get(target_owner).cloned().unwrap_or(Json::Null);
        if !saved.is_null() {
            target_entry = json_map(Some(&saved));
        }
        target_globals = json_map(target_entry.get("globals"));
        target_atoms = json_map(target_entry.get("atoms"));
    }
    let before = Json::object([
        ("globals", map_json(&target_globals)),
        ("atoms", map_json(&target_atoms)),
    ]);
    let assignment_count = json_map(target_globals.get("thread-project-assignments")).len();
    let source_globals = json_map(Some(&source.globals));
    for (key, source_value) in &source_globals {
        if matches!(key.as_str(), "project-order" | "pinned-project-ids") {
            let mut combined: Vec<Json> = Vec::new();
            for item in target_globals
                .get(key)
                .and_then(Json::as_array)
                .unwrap_or(&[])
                .iter()
                .chain(source_value.as_array().unwrap_or(&[]).iter())
            {
                if !item.is_null() && !combined.iter().any(|existing| existing == item) {
                    combined.push(item.clone());
                }
            }
            target_globals.insert(key.clone(), Json::Array(combined));
        } else if key == "selected-project" {
            let existing_truthy = target_globals.get(key).is_some_and(Json::truthy);
            if !existing_truthy {
                target_globals.insert(key.clone(), source_value.clone());
            }
        } else {
            let merged = merge_workspace_map(target_globals.get(key), Some(source_value), key)?;
            target_globals.insert(key.clone(), merged);
        }
    }
    for (atom, value) in json_map(Some(&source.atoms)) {
        target_atoms.entry(atom).or_insert(value);
    }
    if json_map(target_globals.get("thread-project-assignments")).len() > assignment_count {
        let key = "app-server-projects-migration-by-host";
        let mut migrations = json_map(target_globals.get(key));
        for (host_key, value) in migrations.clone() {
            if !host_key.starts_with("local:") {
                continue;
            }
            let mut migration = json_map(Some(&value));
            migration.insert("threadAssignmentsMigrated".to_owned(), Json::Bool(false));
            migration.insert(
                "threadAssignmentsReadMigrated".to_owned(),
                Json::Bool(false),
            );
            let mut pending: Vec<Json> = migration
                .get("pendingThreadAssignmentIds")
                .and_then(Json::as_array)
                .unwrap_or(&[])
                .to_vec();
            for id in json_map(source.globals.get("thread-project-assignments")).keys() {
                let value = Json::from(id);
                if !pending.contains(&value) {
                    pending.push(value);
                }
            }
            migration.insert(
                "pendingThreadAssignmentIds".to_owned(),
                Json::Array(pending),
            );
            migrations.insert(host_key, map_json(&migration));
        }
        target_globals.insert(key.to_owned(), map_json(&migrations));
    }
    let after = Json::object([
        ("globals", map_json(&target_globals)),
        ("atoms", map_json(&target_atoms)),
    ]);
    if json_compact(&before) == json_compact(&after) {
        return Ok(None);
    }
    if active {
        for key in source_globals.keys() {
            if let Some(value) = target_globals.get(key) {
                doc.insert(key.clone(), value.clone());
            }
        }
        doc.insert(
            "electron-persisted-atom-state".to_owned(),
            map_json(&target_atoms),
        );
    } else {
        target_entry.insert("globals".to_owned(), map_json(&target_globals));
        target_entry.insert("atoms".to_owned(), map_json(&target_atoms));
        inactive.insert(target_owner.to_owned(), map_json(&target_entry));
        let mut updated_scope = scope;
        updated_scope.insert("inactive".to_owned(), map_json(&inactive));
        doc.insert(
            "electron-account-renderer-state-v1".to_owned(),
            map_json(&updated_scope),
        );
    }
    Ok(Some(map_json(&doc)))
}

/// Result of reading a credential path that distinguishes proven absence from
/// any unreadable file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRead {
    Missing,
    Present(Vec<u8>),
}

#[derive(Debug)]
pub enum PublishError {
    Changed,
    // Only a writer that completed the rename may report this.
    Published(String),
    Expired,
    Io(String),
}
impl From<String> for PublishError {
    fn from(error: String) -> Self {
        Self::Io(error)
    }
}
impl From<PublishError> for String {
    fn from(error: PublishError) -> Self {
        match error {
            PublishError::Changed => "账号或项目状态已变化".into(),
            PublishError::Expired => "额度确认已过期".into(),
            PublishError::Published(message) | PublishError::Io(message) => message,
        }
    }
}
impl PublishError {
    fn failure(self, fallback: &'static str) -> SwitchFailure {
        let code = match self {
            Self::Changed => "concurrent_mutation",
            Self::Expired => "quota_expired",
            Self::Published(_) | Self::Io(_) => fallback,
        };
        SwitchFailure::new(code, String::from(self))
    }
}
pub(crate) const SWITCH_RESERVE: i64 = 15;
impl SwitchRequest {
    pub(crate) fn has_budget(&self, now: i64) -> bool {
        self.automatic
            .as_ref()
            .is_none_or(|a| a.quota_valid_until.saturating_sub(now) >= SWITCH_RESERVE)
            && self.preflight_expiry.is_none_or(|at| {
                at.saturating_duration_since(std::time::Instant::now())
                    >= Duration::from_secs(SWITCH_RESERVE as u64)
            })
    }
}
/// Replaceable file/credential I/O boundary for deterministic failure injection.
pub trait SwitchIo {
    fn assert_safe(&self, path: &Path) -> Result<(), String>;
    fn read_raw(&self, path: &Path) -> Result<FileRead, String>;
    fn read_credential(&self, store: &Store, path: &Path) -> Result<Vec<u8>, String>;
    fn write_snapshot(&self, store: &Store, email: &str, raw: &[u8]) -> Result<(), String>;
    fn read_snapshot(&self, store: &Store, email: &str) -> Result<Vec<u8>, String>;
    fn write_recovery(&self, store: &Store, path: &Path, raw: &[u8]) -> Result<(), String>;
    fn read_recovery(&self, store: &Store, path: &Path) -> Result<Vec<u8>, String>;
    fn stage_temp(
        &self,
        directory: &Path,
        bytes: &[u8],
        times: Option<(u64, u64)>,
    ) -> Result<PathBuf, String>;
    fn publish_temp(
        &self,
        temp: &Path,
        destination: &Path,
        expected: Option<&[u8]>,
        before_publish: &mut dyn FnMut() -> Result<(), PublishError>,
    ) -> Result<(), PublishError>;
    fn remove_temp(&self, path: &Path);
    fn read_live_readback(&self, store: &Store) -> Result<Vec<u8>, String>;
    fn remove_file(&self, path: &Path) -> Result<(), String>;
    fn file_times(&self, path: &Path) -> Result<(u64, u64), String>;
    fn write_journal(&self, store: &Store, document: &Json) -> Result<(), String>;
    fn read_journal(&self, store: &Store) -> Result<Option<Json>, String>;
    fn write_workspace_backup(&self, store: &Store, path: &Path, raw: &[u8]) -> Result<(), String>;
    fn read_workspace_backup(&self, store: &Store, path: &Path) -> Result<Vec<u8>, String>;
    fn replace_workspace(
        &self,
        store: &Store,
        path: &Path,
        new_bytes: &[u8],
        expected: &[u8],
        before_publish: &mut dyn FnMut() -> Result<(), PublishError>,
    ) -> Result<(), PublishError>;
    fn restore_workspace(
        &self,
        path: &Path,
        original: &[u8],
        expected_current: &[u8],
        times: (u64, u64),
    ) -> Result<(), String>;
    fn restore_live(
        &self,
        store: &Store,
        original: Option<&[u8]>,
        expected_current: Option<&[u8]>,
        times: Option<(u64, u64)>,
    ) -> Result<(), String>;
    fn park_remove_live(&self, store: &Store, expected_current: &[u8]) -> Result<(), String>;
}

/// Production file implementation backed by the portable credential store.
pub struct StoreSwitchIo;

static STORE_SWITCH_IO: StoreSwitchIo = StoreSwitchIo;

/// Acquire after the snapshot lock, in the same order as quota renewal.
pub(crate) fn lock_auth(store: &Store) -> Result<std::fs::File, String> {
    let path =
        assert_safe_path(&store.codex_home().join("auth.lock")).map_err(|e| e.to_string())?;
    fs::create_dir_all(store.codex_home()).map_err(|e| e.to_string())?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| e.to_string())?;
    file.try_lock().map_err(|e| e.to_string())?;
    Ok(file)
}

/// Publish a rotation under the credential store lock held by the caller.
pub(crate) fn publish_credential_rotation(
    path: &Path,
    previous: &[u8],
    replacement: &[u8],
) -> Result<(), String> {
    // The caller holds auth.lock for cooperative atomic writers; deny writes
    // to the original file handle as well while it is compared and replaced.
    #[cfg(windows)]
    let _write_guard = {
        use std::os::windows::fs::OpenOptionsExt;
        let path = assert_safe_path(path).map_err(|error| error.to_string())?;
        OpenOptions::new()
            .read(true)
            .share_mode(5)
            .open(path)
            .map_err(|error| error.to_string())?
    };
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid credential path".to_owned())?;
    let io = &STORE_SWITCH_IO;
    let temp = io.stage_temp(parent, replacement, None)?;
    let result = io.publish_temp(&temp, path, Some(previous), &mut || Ok(()));
    if result.is_err() {
        io.remove_temp(&temp);
    }
    result.map_err(String::from)
}

fn system_time(nanoseconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(nanoseconds)
}

fn time_ns(value: Result<SystemTime, std::io::Error>) -> Option<u64> {
    value
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos().min(u128::from(u64::MAX)) as u64)
}

impl StoreSwitchIo {
    fn read_raw_impl(path: &Path) -> Result<FileRead, String> {
        match fs::read(path) {
            Ok(bytes) => Ok(FileRead::Present(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(FileRead::Missing),
            Err(error) => Err(error.to_string()),
        }
    }

    fn stage_temp_impl(
        directory: &Path,
        bytes: &[u8],
        times: Option<(u64, u64)>,
    ) -> Result<PathBuf, String> {
        assert_safe_path(directory).map_err(|error| error.to_string())?;
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        let mut attempt = 0;
        let temp = loop {
            let candidate = directory.join(format!(".nx-{}.tmp", nx_vault::random_hex(16)));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(_) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 4 => {
                    attempt += 1;
                }
                Err(error) => return Err(error.to_string()),
            }
        };
        let result = (|| -> Result<(), String> {
            secure_private_path(&temp).map_err(|error| error.0)?;
            let mut stream = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&temp)
                .map_err(|error| error.to_string())?;
            stream
                .write_all(bytes)
                .and_then(|_| stream.flush())
                .and_then(|_| stream.sync_all())
                .map_err(|error| error.to_string())?;
            let verify = fs::read(&temp).map_err(|error| error.to_string())?;
            if verify != bytes {
                return Err("Credential file verification failed".to_owned());
            }
            if let Some((accessed, modified)) = times {
                let stream = OpenOptions::new()
                    .write(true)
                    .open(&temp)
                    .map_err(|error| error.to_string())?;
                stream
                    .set_times(
                        FileTimes::new()
                            .set_accessed(system_time(accessed))
                            .set_modified(system_time(modified)),
                    )
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result.map(|_| temp)
    }

    fn publish_temp_impl(
        temp: &Path,
        destination: &Path,
        expected: Option<&[u8]>,
        before_publish: &mut dyn FnMut() -> Result<(), PublishError>,
    ) -> Result<(), PublishError> {
        const DELAYS_MS: [u64; 6] = [0, 10, 20, 40, 80, 160];
        let mut last_error: Option<String> = None;
        for (attempt, delay) in DELAYS_MS.iter().enumerate() {
            if *delay > 0 {
                std::thread::sleep(Duration::from_millis(*delay));
            }
            assert_safe_path(destination).map_err(|error| error.to_string())?;
            match Self::read_raw_impl(destination)? {
                FileRead::Missing if expected.is_none() => {}
                FileRead::Present(current) if expected == Some(current.as_slice()) => {}
                _ => return Err(PublishError::Changed),
            }
            before_publish()?;
            // The callback can block while inspecting writers and snapshots.
            match Self::read_raw_impl(destination)? {
                FileRead::Missing if expected.is_none() => {}
                FileRead::Present(current) if expected == Some(current.as_slice()) => {}
                _ => return Err(PublishError::Changed),
            }
            match fs::rename(temp, destination) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    last_error = Some(error.to_string());
                    if attempt + 1 == DELAYS_MS.len() {
                        break;
                    }
                }
                Err(error) => return Err(error.to_string().into()),
            }
        }
        Err(last_error
            .unwrap_or_else(|| "atomic replacement failed".to_owned())
            .into())
    }
}

impl SwitchIo for StoreSwitchIo {
    fn assert_safe(&self, path: &Path) -> Result<(), String> {
        assert_safe_path(path)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn read_raw(&self, path: &Path) -> Result<FileRead, String> {
        Self::read_raw_impl(path)
    }

    fn read_credential(&self, _store: &Store, path: &Path) -> Result<Vec<u8>, String> {
        read_credential_bytes(path).map_err(|error| error.to_string())
    }

    fn write_snapshot(&self, store: &Store, email: &str, raw: &[u8]) -> Result<(), String> {
        store.write_snapshot(email, raw).map_err(|error| error.0)
    }

    fn read_snapshot(&self, store: &Store, email: &str) -> Result<Vec<u8>, String> {
        store.read_snapshot(email).map_err(|error| error.0)
    }

    fn write_recovery(&self, _store: &Store, path: &Path, raw: &[u8]) -> Result<(), String> {
        write_credential_bytes(path, raw, None).map_err(|error| error.to_string())
    }

    fn read_recovery(&self, _store: &Store, path: &Path) -> Result<Vec<u8>, String> {
        read_credential_bytes(path).map_err(|error| error.to_string())
    }

    fn stage_temp(
        &self,
        directory: &Path,
        bytes: &[u8],
        times: Option<(u64, u64)>,
    ) -> Result<PathBuf, String> {
        Self::stage_temp_impl(directory, bytes, times)
    }

    fn publish_temp(
        &self,
        temp: &Path,
        destination: &Path,
        expected: Option<&[u8]>,
        before_publish: &mut dyn FnMut() -> Result<(), PublishError>,
    ) -> Result<(), PublishError> {
        Self::publish_temp_impl(temp, destination, expected, before_publish)
    }

    fn remove_temp(&self, path: &Path) {
        let _ = fs::remove_file(path);
    }

    fn read_live_readback(&self, store: &Store) -> Result<Vec<u8>, String> {
        match Self::read_raw_impl(store.auth_path())? {
            FileRead::Missing => Err("live credential missing after publish".to_owned()),
            FileRead::Present(raw) => {
                decode_credential_bytes(&raw).map_err(|error| error.to_string())
            }
        }
    }

    fn remove_file(&self, path: &Path) -> Result<(), String> {
        assert_safe_path(path).map_err(|error| error.to_string())?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    fn file_times(&self, path: &Path) -> Result<(u64, u64), String> {
        let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
        let modified = time_ns(metadata.modified()).unwrap_or(0);
        let accessed = time_ns(metadata.accessed()).unwrap_or(modified);
        Ok((accessed, modified))
    }

    fn write_journal(&self, store: &Store, document: &Json) -> Result<(), String> {
        let path = store.data_dir().join(SWITCH_JOURNAL_FILE);
        store
            .write_raw_private(
                &path,
                &document.to_bytes().map_err(|error| error.to_string())?,
            )
            .map_err(|error| error.0)
    }

    fn read_journal(&self, store: &Store) -> Result<Option<Json>, String> {
        let path = store.data_dir().join(SWITCH_JOURNAL_FILE);
        match Self::read_raw_impl(&path)? {
            FileRead::Missing => Ok(None),
            FileRead::Present(raw) => {
                let value =
                    Json::parse_bytes(&raw).map_err(|_| "invalid switch journal".to_owned())?;
                if matches!(value, Json::Object(_)) {
                    Ok(Some(value))
                } else {
                    Err("invalid switch journal".to_owned())
                }
            }
        }
    }

    fn write_workspace_backup(&self, store: &Store, path: &Path, raw: &[u8]) -> Result<(), String> {
        let _ = (store, path);
        write_credential_bytes(path, raw, None).map_err(|error| error.to_string())
    }

    fn read_workspace_backup(&self, _store: &Store, path: &Path) -> Result<Vec<u8>, String> {
        read_credential_bytes(path).map_err(|error| error.to_string())
    }

    fn replace_workspace(
        &self,
        _store: &Store,
        path: &Path,
        new_bytes: &[u8],
        expected: &[u8],
        before_publish: &mut dyn FnMut() -> Result<(), PublishError>,
    ) -> Result<(), PublishError> {
        let parent = path
            .parent()
            .ok_or_else(|| "workspace path has no parent".to_owned())?;
        let temp = self.stage_temp(parent, new_bytes, None)?;
        let result = self.publish_temp(&temp, path, Some(expected), before_publish);
        if result.is_err() {
            self.remove_temp(&temp);
        }
        result
    }

    fn restore_workspace(
        &self,
        path: &Path,
        original: &[u8],
        expected_current: &[u8],
        times: (u64, u64),
    ) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or_else(|| "workspace path has no parent".to_owned())?;
        let temp = self.stage_temp(parent, original, Some(times))?;
        let result = self.publish_temp(&temp, path, Some(expected_current), &mut || Ok(()));
        if result.is_err() {
            self.remove_temp(&temp);
        }
        result.map_err(String::from)
    }

    fn restore_live(
        &self,
        store: &Store,
        original: Option<&[u8]>,
        expected_current: Option<&[u8]>,
        times: Option<(u64, u64)>,
    ) -> Result<(), String> {
        match original {
            Some(bytes) => {
                let parent = store
                    .auth_path()
                    .parent()
                    .map(Path::to_path_buf)
                    .ok_or_else(|| "live credential path has no parent".to_owned())?;
                let temp = self.stage_temp(&parent, bytes, times)?;
                let result =
                    self.publish_temp(&temp, store.auth_path(), expected_current, &mut || Ok(()));
                if result.is_err() {
                    self.remove_temp(&temp);
                }
                result.map_err(String::from)
            }
            None => self.restore_live_removal(store, expected_current),
        }
    }

    fn park_remove_live(&self, store: &Store, expected_current: &[u8]) -> Result<(), String> {
        self.assert_safe(store.auth_path())?;
        match Self::read_raw_impl(store.auth_path())? {
            FileRead::Present(current) if current == expected_current => {
                fs::remove_file(store.auth_path()).map_err(|error| error.to_string())
            }
            FileRead::Missing => {
                Err("Active credential disappeared during account switch".to_owned())
            }
            FileRead::Present(_) => {
                Err("Active credential changed during account switch".to_owned())
            }
        }
    }
}

impl StoreSwitchIo {
    fn restore_live_removal(
        &self,
        store: &Store,
        expected_current: Option<&[u8]>,
    ) -> Result<(), String> {
        self.assert_safe(store.auth_path())?;
        match Self::read_raw_impl(store.auth_path())? {
            FileRead::Missing => Ok(()),
            FileRead::Present(current) => match expected_current {
                Some(expected) if current == expected => {
                    fs::remove_file(store.auth_path()).map_err(|error| error.to_string())
                }
                _ => Err("Active credential changed during account switch".to_owned()),
            },
        }
    }
}

#[derive(Debug, Clone)]
struct CrashJournal {
    first_failure: Json,
    stage: String,
    recovery_needed: bool,
    hashes: BTreeMap<String, String>,
    history: Vec<(String, String)>,
}

impl CrashJournal {
    fn new() -> Self {
        Self {
            first_failure: Json::Null,
            stage: "preparing".to_owned(),
            recovery_needed: false,
            hashes: BTreeMap::new(),
            history: Vec::new(),
        }
    }

    fn from_json(document: &Json) -> Result<Self, String> {
        let invalid = || "invalid switch journal".to_owned();
        let text = |v: &Json| v.as_str().map(str::to_owned).ok_or_else(invalid);
        let hashes = json_map(document.get("hashes"))
            .into_iter()
            .map(|(key, v)| Ok((key, text(&v)?)))
            .collect::<Result<_, String>>()?;
        let history = document
            .get("history")
            .and_then(Json::as_array)
            .ok_or_else(invalid)?
            .iter()
            .map(|row| {
                Ok((
                    text(row.get("stage").ok_or_else(invalid)?)?,
                    text(row.get("hash").ok_or_else(invalid)?)?,
                ))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            stage: text(document.get("stage").ok_or_else(invalid)?)?,
            recovery_needed: document.bool_at("recovery_needed").ok_or_else(invalid)?,
            first_failure: document.get("first_failure").cloned().unwrap_or(Json::Null),
            hashes,
            history,
        })
    }
    fn to_json(&self) -> Json {
        let history = self
            .history
            .iter()
            .map(|(stage, hash)| Json::object([("stage", stage.into()), ("hash", hash.into())]))
            .collect();
        Json::object([
            ("version", JOURNAL_VERSION.into()),
            ("first_failure", self.first_failure.clone()),
            ("stage", (&self.stage).into()),
            ("recovery_needed", self.recovery_needed.into()),
            ("hashes", map_json(&self.hashes)),
            ("history", Json::Array(history)),
        ])
    }

    fn save_times(&mut self, key: &str, times: Option<(u64, u64)>) {
        if let Some((a, b)) = times {
            self.hashes.insert(key.into(), format!("{a:032x}{b:032x}"));
        }
    }
    fn times(&self, key: &str) -> Option<(u64, u64)> {
        let t = self.hashes.get(key)?;
        Some((
            u64::from_str_radix(t.get(..32)?, 16).ok()?,
            u64::from_str_radix(t.get(32..)?, 16).ok()?,
        ))
    }
    fn set_hash(&mut self, key: &str, bytes: Option<&[u8]>) {
        let value = match bytes {
            Some(bytes) => raw_digest(bytes),
            None => "missing".to_owned(),
        };
        self.hashes.insert(key.to_owned(), value);
    }

    fn remember(&mut self, code: &'static str) {
        if self.first_failure == Json::Null {
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            self.first_failure = Json::object([
                ("stage", Json::from(self.stage.clone())),
                ("category", Json::from(code)),
                ("at", Json::Int(at as i64)),
            ]);
        }
    }

    fn record(&mut self, stage: &str, recovery_needed: bool) -> Json {
        self.stage = stage.to_owned();
        self.recovery_needed = recovery_needed;
        let mut payload = format!("{stage}|{recovery_needed}");
        for (key, value) in &self.hashes {
            payload.push('|');
            payload.push_str(key);
            payload.push('=');
            payload.push_str(value);
        }
        let hash = raw_digest(payload.as_bytes());
        self.history.push((stage.to_owned(), hash));
        self.to_json()
    }
}

fn is_terminal_journal(journal: &CrashJournal) -> bool {
    matches!(
        journal.stage.as_str(),
        "committed" | "rolled_back" | "recovery_cleared"
    ) && !journal.recovery_needed
}

/// Report whether an unfinished or recovery-needed switch journal blocks a
/// blind replay. Unreadable journals fail closed.
pub fn recovery_needed(store: &Store) -> bool {
    journal_requires_recovery(store).unwrap_or(true)
}

/// Inspect the crash journal without changing any file.
pub fn journal_requires_recovery(store: &Store) -> Result<bool, String> {
    pending_journal(&STORE_SWITCH_IO, store)
}
fn pending_journal(io: &dyn SwitchIo, store: &Store) -> Result<bool, String> {
    let Some(doc) = io.read_journal(store)? else {
        return Ok(false);
    };
    Ok(!is_terminal_journal(&CrashJournal::from_json(&doc)?))
}

/// Reconcile a durable commit, or compensate a verified pre-commit publish.
pub(crate) fn recover_switch(
    store: &Store,
    process: &dyn ProcessPort,
    clock: &dyn Clock,
) -> Result<(), String> {
    let _lock = nx_vault::exclusive_store_lock(store.snapshots_dir())
        .map_err(|_| "账号正在使用，请稍后重试".to_owned())?;
    let io = &STORE_SWITCH_IO;
    let cannot_confirm = || "无法确认当前账号与恢复记录一致，请检查桌面端登录状态后重试".to_owned();
    let Some(document) = io.read_journal(store).map_err(|_| cannot_confirm())? else {
        return Ok(());
    };
    let mut journal = CrashJournal::from_json(&document).map_err(|_| cannot_confirm())?;
    if is_terminal_journal(&journal) {
        return Ok(());
    }
    let hash = |key: &str| journal.hashes.get(key).map(String::as_str);
    let live = match io
        .read_raw(store.auth_path())
        .map_err(|_| cannot_confirm())?
    {
        FileRead::Missing => None,
        FileRead::Present(raw) => Some(raw),
    };
    let live_hash = live.as_deref().map(raw_digest);
    let live_hash = live_hash.as_deref().unwrap_or("missing");
    let workspace = store.codex_home().join(WORKSPACE_STATE_FILE);
    let workspace_matches = |key: &str| {
        hash(key)
            .is_none_or(|expected| store.raw_fingerprint(&workspace).as_deref() == Some(expected))
    };
    let origin_verified =
        hash("origin_auth") == Some(live_hash) && workspace_matches("workspace_before");
    let pending = journal.stage == "commit_pending"
        || journal
            .history
            .iter()
            .any(|(stage, _)| stage == "commit_pending");
    let legacy_committed = !pending
        && journal
            .history
            .iter()
            .any(|(stage, _)| stage == "committed");
    // Snapshot and continuation locks are taken in the same order as a switch.
    // A missing or damaged projection is not proof that the transaction failed.
    let _continuation_lock = if pending {
        Some(
            nx_vault::atomic::exclusive_file_lock(&store.data_dir().join("continuation.lock"))
                .map_err(|_| cannot_confirm())?,
        )
    } else {
        None
    };
    let mut pending_rollback = false;
    let mut committed = false;
    if pending {
        let path = store.data_dir().join("continuation.json");
        io.assert_safe(&path).map_err(|_| cannot_confirm())?;
        let FileRead::Present(raw) = io.read_raw(&path).map_err(|_| cannot_confirm())? else {
            return Err(cannot_confirm());
        };
        let data = Json::parse_bytes(&raw).map_err(|_| cannot_confirm())?;
        if data.int_at("version") != Some(1) {
            return Err(cannot_confirm());
        }
        let facts = nx_continuation::SwitchFact::from_switches(&data);
        let ours = |fact: &nx_continuation::SwitchFact| {
            hash("operation") == Some(raw_digest(fact.operation_id.as_bytes()).as_str())
        };
        if let Some(fact) = facts.last().filter(|fact| ours(fact)) {
            // The atomic database replacement won. Finish the journal without
            // reapplying a fact or duplicating continuation work.
            committed = hash("commit_origin") == Some(fact.origin_auth_sha.as_str())
                && hash("live_after") == Some(live_hash)
                && fact.target_auth_sha == live_hash
                && live
                    .as_deref()
                    .and_then(|raw| credential_identity(raw).ok())
                    .is_some_and(|identity| {
                        fact.target.eq_ignore_ascii_case(&identity.email)
                            && fact.expected_account_key == identity.account_key
                    })
                && workspace_matches("workspace_after");
            if !committed {
                return Err(cannot_confirm());
            }
        } else {
            let before = switch_history_digest(&data).ok_or_else(cannot_confirm)?;
            if facts.iter().any(ours) || hash("switches_before") != Some(before.as_str()) {
                return Err(cannot_confirm());
            }
            // The old projection is still authoritative. Only the verified
            // post-restart credential may be compensated, including a rotation.
            pending_rollback = journal.stage == "commit_pending"
                && hash("live_after") == Some(live_hash)
                && live
                    .as_deref()
                    .and_then(|raw| credential_identity(raw).ok())
                    .is_some_and(|id| {
                        hash("target_identity") == Some(switch_identity_hash(&id).as_str())
                    });
        }
    }
    let target_verified = committed
        || legacy_committed
            && workspace_matches("workspace_after")
            && live.as_deref().is_some_and(|raw| {
                let Ok(identity) = credential_identity(raw) else {
                    return false;
                };
                if hash("live_after") == Some(live_hash) {
                    return true;
                }
                if hash("target_identity") == Some(switch_identity_hash(&identity).as_str()) {
                    return true;
                }
                let Ok(path) = store.snapshot_path(&identity.email) else {
                    return false;
                };
                let Ok(FileRead::Present(snapshot)) = io.read_raw(&path) else {
                    return false;
                };
                hash("target_file") == Some(raw_digest(raw_digest(&snapshot).as_bytes()).as_str())
                    && credential_identity(&snapshot).is_ok_and(|target| target == identity)
            });
    if !origin_verified && !target_verified {
        // Project restores never publish auth. Older journals contain only
        // the original credential and the two workspace digests.
        let projects_only = !pending
            && !legacy_committed
            && live.is_some()
            && hash("origin_auth") == Some(live_hash)
            && hash("workspace_before").is_some()
            && hash("workspace_after").is_some()
            && workspace_matches("workspace_after")
            && matches!(
                journal.stage.as_str(),
                "workspace_backed_up"
                    | "workspace_replaced"
                    | "desktop_restart"
                    | "recovery_needed"
            )
            && journal.hashes.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "origin_auth"
                        | "workspace_before"
                        | "workspace_after"
                        | "workspace_times"
                        | "projects_only"
                )
            })
            && hash("projects_only").map_or(journal.hashes.len() == 3, |v| {
                v == raw_digest(b"restore-projects")
            });
        if legacy_committed
            || pending && !pending_rollback
            || !pending
                && !projects_only
                && (hash("replacement") != Some(live_hash)
                    || !matches!(
                        journal.stage.as_str(),
                        "publish_pending"
                            | "live_replaced"
                            | "live_verified"
                            | "workspace_backed_up"
                            | "workspace_replaced"
                            | "desktop_restart"
                    ))
            || !workspace_matches("workspace_before") && !workspace_matches("workspace_after")
        {
            return Err(cannot_confirm());
        }
        let owner = AccountSwitch::new(store, process, clock, io);
        let original = if projects_only {
            live.clone()
        } else if hash("origin_auth") == Some("missing") {
            None
        } else {
            let id = hash("backup_id")
                .filter(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
                .ok_or_else(cannot_confirm)?;
            let path = store
                .recovery_dir()
                .join(format!("{AUTH_RECOVERY_PREFIX}{id}.json"));
            io.assert_safe(&path).map_err(|_| cannot_confirm())?;
            let raw = io
                .read_recovery(store, &path)
                .map_err(|_| cannot_confirm())?;
            if hash("origin_auth") != Some(raw_digest(&raw).as_str())
                || hash("origin_auth") != hash("recovery")
            {
                return Err(cannot_confirm());
            }
            Some(raw)
        };
        let repair_workspace = if !workspace_matches("workspace_before") {
            let path = store.recovery_dir().join(WORKSPACE_RECOVERY_FILE);
            io.assert_safe(&path).map_err(|_| cannot_confirm())?;
            let original = io
                .read_workspace_backup(store, &path)
                .map_err(|_| cannot_confirm())?;
            let FileRead::Present(current) =
                io.read_raw(&workspace).map_err(|_| cannot_confirm())?
            else {
                return Err(cannot_confirm());
            };
            if hash("workspace_before") != Some(raw_digest(&original).as_str())
                || hash("workspace_after") != Some(raw_digest(&current).as_str())
            {
                return Err(cannot_confirm());
            }
            Some((original, current))
        } else {
            None
        };
        let writers = owner.pin_writers().map_err(|_| cannot_confirm())?;
        let running = writers.is_some();
        if let Some(check) = writers {
            if !process.can_stop_desktop(store.codex_home(), clock.now_unix()) {
                return Err(cannot_confirm());
            }
            owner.stop_writers(check).map_err(|_| cannot_confirm())?;
        }
        let repair = || -> Result<(), String> {
            owner.verify_writers_stopped(running)?;
            if !matches!(io.read_raw(store.auth_path())?,FileRead::Present(raw) if Some(&raw)==live.as_ref())
            {
                return Err(cannot_confirm());
            }
            if let Some((before, after)) = repair_workspace {
                io.restore_workspace(
                    &workspace,
                    &before,
                    &after,
                    journal
                        .times("workspace_times")
                        .unwrap_or(io.file_times(&workspace)?),
                )?;
            }
            if !workspace_matches("workspace_before") {
                return Err(cannot_confirm());
            }
            owner.verify_writers_stopped(running)?;
            if !projects_only {
                io.restore_live(
                    store,
                    original.as_deref(),
                    live.as_deref(),
                    journal.times("live_times"),
                )?;
            }
            let restored = match io.read_raw(store.auth_path())? {
                FileRead::Present(raw) => Some(raw),
                FileRead::Missing => None,
            };
            if original != restored || !workspace_matches("workspace_before") {
                return Err(cannot_confirm());
            }
            Ok(())
        };
        repair().map_err(|_| cannot_confirm())?;
        if running {
            process.start_desktop().map_err(|_| cannot_confirm())?;
        }
    }
    update_journal(io, store, &mut journal, "recovery_cleared", false)
        .map_err(|_| "无法保存账号恢复状态，请重试".to_owned())
}

// Hash the switch list only. Background work may advance independently.
fn switch_history_digest(data: &Json) -> Option<String> {
    let switches = data.get("switches")?;
    switches.as_array()?;
    Some(raw_digest(&switches.to_bytes().ok()?))
}

fn switch_identity_hash(identity: &CredentialIdentity) -> String {
    raw_digest(
        json_compact(&Json::Array(vec![
            Json::from(identity.email.to_ascii_lowercase()),
            Json::from(&identity.account_id),
            Json::from(&identity.account_key),
            identity
                .renderer_owner
                .as_ref()
                .map_or(Json::Null, Json::from),
        ]))
        .as_bytes(),
    )
}

fn update_journal(
    io: &dyn SwitchIo,
    store: &Store,
    journal: &mut CrashJournal,
    stage: &str,
    recovery_needed: bool,
) -> Result<(), String> {
    let mut next = journal.clone();
    io.write_journal(store, &next.record(stage, recovery_needed))?;
    *journal = next;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LiveState {
    Missing,
    Present {
        raw: Vec<u8>,
        identity: Box<CredentialIdentity>,
        times: Option<(u64, u64)>,
    },
}

// None means that the identity service was temporarily unavailable.
// An explicit rejection must never be overridden by matching local claims.
type RotationVerifier<'a> = dyn Fn(&CredentialIdentity, &[u8]) -> Option<bool> + 'a;

pub struct AccountSwitch<'a> {
    pub store: &'a Store,
    pub process: &'a dyn ProcessPort,
    pub clock: &'a dyn Clock,
    pub io: &'a dyn SwitchIo,
    progress: Option<&'a dyn Fn(SwitchStage)>,
    verify_rotation: Option<&'a RotationVerifier<'a>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchStage {
    CheckingTarget,
    StoppingDesktop,
    SavingCredential,
    ReplacingCredential,
    VerifyingCredential,
    RestoringProjects,
    RestartingDesktop,
    RollingBack,
}

impl<'a> AccountSwitch<'a> {
    pub fn new(
        store: &'a Store,
        process: &'a dyn ProcessPort,
        clock: &'a dyn Clock,
        io: &'a dyn SwitchIo,
    ) -> Self {
        Self {
            store,
            process,
            clock,
            io,
            progress: None,
            verify_rotation: None,
        }
    }

    fn report(&self, stage: SwitchStage) {
        if let Some(progress) = self.progress {
            progress(stage);
        }
    }

    fn prepare_lock(
        &self,
        journal: &Path,
        restore: bool,
    ) -> Result<nx_vault::FileLock, SwitchFailure> {
        let fail = |code, message: String| {
            let mut e = SwitchFailure::new(code, message);
            e.journal_path = Some(journal.to_owned());
            e
        };
        self.store
            .ensure_layout()
            .map_err(|e| fail("layout_failed", e.0))?;
        let recovery = self.store.recovery_dir();
        let files = [self.store.auth_path(), &recovery, self.store.data_dir()];
        let roots = [self.store.root(), self.store.snapshots_dir()];
        for path in roots
            .into_iter()
            .chain(files.into_iter().filter(|_| restore))
        {
            self.io.assert_safe(path).map_err(|e| {
                if restore {
                    fail("reparse_point", e)
                } else {
                    SwitchFailure::new("reparse_point", e)
                }
            })?;
        }
        nx_vault::exclusive_store_lock(self.store.snapshots_dir()).map_err(|_| {
            fail(
                "lock_busy",
                "Credential store is busy; retry after the current operation finishes".to_owned(),
            )
        })
    }

    pub fn execute(&self, request: &SwitchRequest) -> Result<SwitchOutcome, SwitchFailure> {
        request.mark_timing("transaction_entry");
        let operation_id = request
            .operation_id
            .clone()
            .unwrap_or_else(|| nx_vault::random_hex(16));
        if let Some(timing) = &request.timing {
            timing.link_operation(&operation_id);
        }
        let source = request.kind.source().to_owned();
        let journal_path = self.store.data_dir().join(SWITCH_JOURNAL_FILE);
        let mut failure = SwitchFailure::new("switch_failed", "账号切换失败");
        failure.journal_path = Some(journal_path.clone());

        let _lock = self.prepare_lock(&journal_path, false)?;
        let safe = |path: &Path| {
            self.io
                .assert_safe(path)
                .map_err(|e| SwitchFailure::new("reparse_point", e))
        };
        request.mark_timing("transaction_lock_acquired");
        if !request.has_budget(self.clock.now_unix()) {
            request.mark_timing("candidate_preflight_expired");
            return Err(SwitchFailure::new("quota_expired", "额度确认已过期"));
        }
        self.ensure_no_pending_journal(&journal_path)?;

        let workspace_path = self.store.codex_home().join(WORKSPACE_STATE_FILE);
        for path in [
            self.store.auth_path(),
            &self.store.recovery_dir(),
            self.store.data_dir(),
            &workspace_path,
        ] {
            safe(path)?;
        }
        let _auth_lock = lock_auth(self.store)
            .map_err(|_| SwitchFailure::new("lock_busy", "当前凭据忙，请重试"))?;
        let live_state = self
            .read_live_state()
            .map_err(|(code, msg)| SwitchFailure::new(code, msg))?;
        if request.expected_current.as_deref().is_some_and(|expected| !matches!(&live_state,LiveState::Present{identity,..} if identity.email.eq_ignore_ascii_case(expected))) {
            return Err(SwitchFailure::new("source_mismatch","当前账号已变化，请重试"));
        }
        let target = if request.kind == SwitchKind::Park {
            None
        } else {
            self.report(SwitchStage::CheckingTarget);
            let email = request
                .target
                .as_deref()
                .filter(|email| valid_email(email) && nx_vault::accounts::safe_email(email).is_ok())
                .ok_or_else(|| SwitchFailure::new("invalid_target", "invalid target"))?;
            let path = self
                .store
                .snapshot_path(email)
                .map_err(|e| SwitchFailure::new("invalid_target", e.0))?;
            safe(&path)?;
            Some(
                self.read_target(&path, email)
                    .map_err(|(code, msg)| SwitchFailure::new(code, msg))?,
            )
        };
        // Same email with a different workspace/account identity is never a
        // harmless already-current switch.
        if let (LiveState::Present { identity, .. }, Some(target)) = (&live_state, target.as_ref())
        {
            if identity.email.eq_ignore_ascii_case(&target.identity.email)
                && (identity.account_id != target.identity.account_id
                    || identity.account_key != target.identity.account_key)
            {
                failure.code = "identity_mismatch";
                failure.message = "目标账号工作区身份与当前账号不一致".to_owned();
                return Err(failure);
            }
        }
        if let Some(target) = target.as_ref() {
            if let Some(automatic) = &request.automatic {
                self.check_automatic_preconditions(automatic, &live_state, target)
                    .map_err(|(code, msg)| SwitchFailure::new(code, msg))?;
            }
            if live_state_is_same_identity(&live_state, target) {
                return Ok(SwitchOutcome {
                    already_current: true,
                    source,
                    operation_id: Some(operation_id),
                    origin: Some(target.identity.email.clone()),
                    target: Some(target.identity.email.clone()),
                    origin_auth_sha: Some(target.content_sha.clone()),
                    target_auth_sha: Some(target.content_sha.clone()),
                    journal_path,
                    ..Default::default()
                });
            }
            self.workspace_for_target(&workspace_path, &target.identity)
                .map_err(|e| SwitchFailure::new("workspace_not_migratable", e))?;
        }
        let writers = self.pin_writers().map_err(|_| {
            SwitchFailure::new("process_probe_failed", "无法确认桌面客户端运行状态")
        })?;

        SwitchTxn::new(self, &live_state, &workspace_path, writers.is_some()).run(
            SwitchPlan::Credential(request, target.as_ref(), operation_id),
            writers,
        )
    }

    pub(crate) fn desktop(
        store: &'a Store,
        process: &'a dyn ProcessPort,
        clock: &'a dyn Clock,
    ) -> Self {
        Self::new(store, process, clock, &STORE_SWITCH_IO)
    }
    pub(crate) fn observing(
        mut self,
        progress: &'a dyn Fn(SwitchStage),
        verify: &'a RotationVerifier<'a>,
    ) -> Self {
        self.progress = Some(progress);
        self.verify_rotation = Some(verify);
        self
    }

    fn save_recovery(&self, path: &Path, raw: &[u8]) -> Result<(), SwitchFailure> {
        let failure = |e| SwitchFailure::new("backup_failed", e);
        self.io
            .write_recovery(self.store, path, raw)
            .map_err(failure)?;
        if self.io.read_recovery(self.store, path).map_err(failure)? != raw {
            return Err(failure("Credential encryption verification failed".into()));
        }
        Ok(())
    }

    fn ensure_no_pending_journal(&self, journal_path: &Path) -> Result<(), SwitchFailure> {
        let mut failure = match pending_journal(self.io, self.store) {
            Ok(false) => return Ok(()),
            Ok(true) => SwitchFailure::new(
                "recovery_needed",
                "上次账号切换未完成；已保留恢复记录，请先人工恢复",
            ),
            Err(e) => SwitchFailure::new("journal_blocked", e),
        };
        failure.recovery_needed = true;
        failure.rollback_complete = false;
        failure.journal_path = Some(journal_path.to_owned());
        Err(failure)
    }

    fn read_live_state(&self) -> Result<LiveState, (&'static str, String)> {
        let path = self.store.auth_path();
        let raw = match self.io.read_raw(path) {
            Ok(FileRead::Missing) => return Ok(LiveState::Missing),
            Ok(FileRead::Present(raw)) => raw,
            Err(error) => return Err(("live_unreadable", error)),
        };
        let identity = credential_identity(&raw).map_err(|error| ("live_unreadable", error))?;
        let times = self.io.file_times(path).ok();
        Ok(LiveState::Present {
            raw,
            identity: Box::new(identity),
            times,
        })
    }

    fn read_target(
        &self,
        path: &Path,
        email: &str,
    ) -> Result<TargetCredential, (&'static str, String)> {
        let raw = match self.io.read_raw(path) {
            Ok(FileRead::Present(raw)) => raw,
            Ok(FileRead::Missing) => {
                return Err(("target_missing", "snapshot not found".to_owned()))
            }
            Err(error) => return Err(("target_unreadable", error)),
        };
        let raw_sha = raw_digest(&raw);
        let plain = self
            .io
            .read_credential(self.store, path)
            .map_err(|error| ("target_unreadable", error))?;
        let identity = credential_identity(&plain).map_err(|error| ("target_identity", error))?;
        if !identity.email.eq_ignore_ascii_case(email) {
            return Err((
                "target_identity",
                "target email does not match snapshot".to_owned(),
            ));
        }
        let content_sha = raw_digest(&plain);
        Ok(TargetCredential {
            path: path.to_path_buf(),
            raw_file_sha: raw_sha,
            plaintext: plain,
            content_sha,
            identity,
        })
    }

    fn check_automatic_preconditions(
        &self,
        automatic: &AutoPreconditions,
        live: &LiveState,
        target: &TargetCredential,
    ) -> Result<(), (&'static str, String)> {
        let LiveState::Present { raw, identity, .. } = live else {
            return Err((
                "live_missing",
                "Active credential disappeared during account switch".to_owned(),
            ));
        };
        if !identity.email.eq_ignore_ascii_case(&automatic.from) {
            return Err((
                "source_mismatch",
                "Active account changed before automatic relay".to_owned(),
            ));
        }
        if raw_digest(raw) != automatic.expected_auth_sha {
            return Err((
                "expected_auth_mismatch",
                "Active credential changed during account switch".to_owned(),
            ));
        }
        if target.raw_file_sha != automatic.expected_target_sha {
            return Err((
                "expected_target_mismatch",
                "Target credential changed before automatic relay".to_owned(),
            ));
        }
        Ok(())
    }

    fn restart_desktop(
        &self,
        wait_ms: u64,
        timing: Option<&crate::switch_timing::SwitchTiming>,
    ) -> Result<crate::ports::DesktopGeneration, SwitchFailure> {
        let timing = timing
            .cloned()
            .unwrap_or_else(|| crate::switch_timing::SwitchTiming::new(self.store.data_dir()));
        let started = std::time::Instant::now();
        let fail = |reason, message: String| {
            timing.restart_failure(reason, started);
            SwitchFailure::new("desktop_restart_failed", message)
        };
        timing.mark("desktop_restart_started");
        self.process
            .start_desktop()
            .map_err(|error| fail("launch_failed", format!("无法启动桌面客户端: {error}")))?;
        // Explorer accepting activation is not evidence of a ready window.
        // A short-lived renderer may disappear between Toolhelp enumeration
        // and session lookup. Retry observation only, never launch twice.
        timing.mark("desktop_launch_requested");
        let wait = |budget: u64| {
            let began = self.clock.monotonic_ms();
            for retry in 0..=3 {
                let elapsed = || self.clock.monotonic_ms().saturating_sub(began);
                match self
                    .process
                    .wait_desktop_generation(budget.saturating_sub(elapsed()))
                {
                    Ok(ready) => return Ok(ready),
                    Err(crate::ports::PortError::Io(_))
                        if retry < 3 && elapsed().saturating_add(200) < budget =>
                    {
                        timing.mark("desktop_window_probe_retry");
                        self.clock.wait_ms(200);
                    }
                    Err(error) => return Err(fail("window_probe_failed", error.to_string())),
                }
            }
            unreachable!()
        };
        let generation = if let Some(window) = wait(wait_ms)? {
            window
        } else {
            let running = || {
                self.desktop_running()
                    .map_err(|e| fail("process_probe_failed", e))
            };
            if !running()? {
                return Err(fail("process_missing", "未检测到桌面进程".into()));
            }
            // Respect caller-supplied short deadlines. Only a live desktop
            // in this session qualifies for one bounded cold-start extension.
            if wait_ms != DEFAULT_DESKTOP_WAIT_MS {
                return Err(fail("window_timeout", "桌面窗口未就绪".into()));
            }
            timing.mark("desktop_process_alive_waiting_window");
            let Some(window) = wait(DESKTOP_WINDOW_GRACE_MS)? else {
                let reason = if running()? {
                    "window_timeout"
                } else {
                    "process_exited"
                };
                return Err(fail(reason, "桌面窗口未就绪".into()));
            };
            window
        };
        self.clock.wait_ms(500);
        self.check_generation(generation)
            .map_err(|error| fail("process_exited", error.message))?;
        timing.mark("window_ready");
        Ok(generation)
    }

    fn check_generation(
        &self,
        expected: crate::ports::DesktopGeneration,
    ) -> Result<(), SwitchFailure> {
        let current = self
            .probe_desktop(|| self.process.wait_desktop_generation(0))
            .map_err(|message| SwitchFailure::new("desktop_restart_failed", message))?;
        if current != Some(expected) {
            return Err(SwitchFailure::new(
                "desktop_restart_failed",
                "桌面窗口启动后已退出或更换",
            ));
        }
        Ok(())
    }

    fn desktop_running(&self) -> Result<bool, String> {
        let probe = || {
            let session = self.process.current_session_id()?;
            self.process
                .desktop_processes()
                .map(|list| list.iter().any(|p| p.session_id == session))
        };
        self.probe_desktop(probe)
    }

    fn probe_desktop<T>(
        &self,
        probe: impl Fn() -> Result<T, crate::ports::PortError>,
    ) -> Result<T, String> {
        for retry in 0..=3 {
            match probe() {
                Err(crate::ports::PortError::Io(_)) if retry < 3 => self.clock.wait_ms(200),
                result => return result.map_err(|error| error.to_string()),
            }
        }
        unreachable!()
    }

    // Stopping a process tree is not atomic. An error may follow the
    // successful exit of the main process, before any file has changed.
    fn stop_failure(&self, error: crate::ports::PortError, wait_ms: u64) -> SwitchFailure {
        let mut failure = SwitchFailure::new("stop_failed", format!("无法停止桌面客户端: {error}"));
        let visible = self.desktop_running().and_then(|running| {
            if running {
                self.probe_desktop(|| self.process.wait_desktop_window(0))
            } else {
                Ok(false)
            }
        });
        let restored = match visible {
            Ok(false) => {
                failure.rollback_order.push("desktop");
                self.restart_desktop(wait_ms, None).is_ok()
            }
            Ok(true) => true,
            Err(_) => false,
        };
        if !restored {
            failure.code = "desktop_restore_pending";
            failure.message = "切换未完成，请手动打开桌面端".into();
        }
        failure
    }

    fn pin_writers(&self) -> Result<Option<DesktopExitCheck>, String> {
        self.probe_desktop(|| self.process.pin_desktop_writers())
    }

    fn stop_writers(&self, check: DesktopExitCheck) -> Result<(), crate::ports::PortError> {
        self.process.stop_desktop()?;
        // An exited generation cannot restart. Verify every original handle
        // before recording writers_stopped, then probe for new roots at publish.
        check()
    }

    fn stop_for_rollback(&self) -> Result<(), String> {
        if let Some(check) = self.pin_writers()? {
            self.stop_writers(check).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn verify_writers_stopped(&self, desktop_was_running: bool) -> Result<(), String> {
        match self.desktop_running() {
            Ok(true) if desktop_was_running => {
                Err("Desktop restarted during account switch".to_owned())
            }
            Ok(true) => Err("Desktop started during account switch".to_owned()),
            Ok(false) => Ok(()),
            Err(error) => Err(format!("Desktop process state unavailable: {error}")),
        }
    }

    fn workspace_for_target(
        &self,
        workspace_path: &Path,
        target: &CredentialIdentity,
    ) -> Result<Option<WorkspaceUpdate>, String> {
        let raw = match self.io.read_raw(workspace_path)? {
            FileRead::Missing => return Ok(None),
            FileRead::Present(raw) => raw,
        };

        Self::workspace_update(raw, target, false)
    }
    fn workspace_update(
        raw: Vec<u8>,
        target: &CredentialIdentity,
        restore: bool,
    ) -> Result<Option<WorkspaceUpdate>, String> {
        let missing =
            || "Desktop account identity unavailable; no workspace changes made".to_owned();
        let owner = target.renderer_owner.as_deref();
        if restore && owner.is_none() {
            return Err(missing());
        }
        let text = utf8_strip_bom(&raw)?;
        let document =
            Json::parse(&text).map_err(|_| "Invalid desktop workspace state".to_owned())?;

        if !restore && document.as_object().is_none() {
            return Err("Invalid desktop workspace state".to_owned());
        }
        let Some(owner) = owner else {
            if !shared_workspace(&document)
                && json_map(document.get("electron-account-renderer-state-v1")).is_empty()
            {
                return Ok(None);
            }
            return Err(missing());
        };
        match workspace_update(&document, owner)? {
            None => Ok(None),
            Some(updated) => {
                let bytes = updated
                    .to_compact()
                    .map_err(|_| "Invalid desktop workspace state".to_owned())?
                    .into_bytes();
                Ok(Some((raw, bytes)))
            }
        }
    }
}

// A fixed-depth undo stack. A populated slot means the corresponding
// publication took effect, even if the I/O call reported a late failure.
#[derive(Default)]
struct RollbackStack {
    desktop: bool,
    live: Option<Option<Vec<u8>>>, // Some(None) is a successful park
    workspace: Option<(String, Vec<u8>)>,
}

#[derive(Default)]
struct Handoff<'a> {
    trigger: Option<&'a Json>,
    desktop_turns: Vec<Json>,
    cli_turns: Vec<Json>,
    orca_turns: Vec<Json>,
    pending_owners: Vec<Json>,
    capture_audit: crate::desktop_resume::CaptureAudit,
}

enum SwitchPlan<'a> {
    Credential(&'a SwitchRequest, Option<&'a TargetCredential>, String),
    Projects(WorkspaceUpdate),
}

struct SwitchTxn<'a> {
    host: &'a AccountSwitch<'a>,
    live: &'a LiveState,
    workspace: &'a Path,
    running: bool,
    started: f64,
    baseline: String,
    journal: CrashJournal,
    journal_path: PathBuf,
    undo: RollbackStack,
    original: Option<Vec<u8>>,
    live_times: Option<(u64, u64)>,
    recovery_path: Option<PathBuf>,
    rejected: Option<Vec<u8>>,
    workspace_backup: Option<PathBuf>,
    workspace_times: Option<(u64, u64)>,
}

impl<'a> SwitchTxn<'a> {
    fn new(
        host: &'a AccountSwitch<'a>,
        live: &'a LiveState,
        workspace: &'a Path,
        running: bool,
    ) -> Self {
        let (original, live_times) = match live {
            LiveState::Present { raw, times, .. } => (Some(raw.clone()), *times),
            LiveState::Missing => (None, None),
        };
        let baseline = raw_digest(
            original
                .as_deref()
                .unwrap_or(MISSING_AUTH_ORIGIN.as_bytes()),
        );
        Self {
            host,
            live,
            workspace,
            running,
            started: host.clock.now_unix() as f64,
            baseline,
            journal: CrashJournal::new(),
            journal_path: host.store.data_dir().join(SWITCH_JOURNAL_FILE),
            undo: Default::default(),
            original,
            live_times,
            recovery_path: None,
            rejected: None,
            workspace_backup: None,
            workspace_times: None,
        }
    }
    fn record(&mut self, stage: &str) -> Result<(), SwitchFailure> {
        update_journal(
            self.host.io,
            self.host.store,
            &mut self.journal,
            stage,
            false,
        )
        .map_err(|e| SwitchFailure::new("journal_failed", e))
    }

    fn run(
        mut self,

        plan: SwitchPlan,
        writers: Option<DesktopExitCheck>,
    ) -> Result<SwitchOutcome, SwitchFailure> {
        let (request, target, operation_id, restore) = match plan {
            SwitchPlan::Credential(r, t, id) => (Some(r), t, Some(id), None),
            SwitchPlan::Projects(update) => (None, None, None, Some(update)),
        };
        let source = request
            .map_or("restore-projects", |r| r.kind.source())
            .to_owned();
        let replace_credential = request.is_some();
        let host = self.host;
        let wait = request.map_or(DEFAULT_DESKTOP_WAIT_MS, |r| r.desktop_wait_ms);
        self.journal
            .set_hash("origin_auth", self.original.as_deref());
        if let Some(target) = target {
            self.journal
                .set_hash("target_auth", Some(&target.plaintext));
            self.journal
                .set_hash("target_file", Some(target.raw_file_sha.as_bytes()));
        }
        if let Some((before, after)) = &restore {
            self.workspace_times = host.io.file_times(self.workspace).ok();
            self.journal
                .set_hash("projects_only", Some(b"restore-projects"));
            self.journal
                .save_times("workspace_times", self.workspace_times);
            self.workspace_backup = Some(self.check_backup_path()?);
            self.workspace_hashes(before, after);
        }
        self.record("prepared").map_err(|mut e| {
            e.journal_path = Some(self.journal_path.clone());
            e
        })?;
        let result = (|| {
            let mut turns = if let Some(r) = request {
                self.backup_auth()?;
                self.capture(r, target.map(|t| &t.identity))?
            } else {
                Handoff::default()
            };
            if let Some(check) = writers {
                self.stop(check, request, wait)?;
            }
            let update = if let Some(r) = request {
                self.snapshot()?;
                self.publish_auth(r, target, &mut turns)?;
                match target {
                    Some(t) if !r.kind.is_automatic() || self.running => host
                        .workspace_for_target(self.workspace, &t.identity)
                        .map_err(|e| SwitchFailure::new("workspace_not_migratable", e))?,
                    _ => None,
                }
            } else {
                match host.read_live_state() {
                    Ok(LiveState::Present { raw, .. }) if Some(&raw) == self.original.as_ref() => {}
                    Ok(LiveState::Present { .. }) => {
                        return Err(SwitchFailure::new(
                            "concurrent_mutation",
                            "Active credential changed during account switch",
                        ))
                    }
                    _ => {
                        return Err(SwitchFailure::new(
                            "concurrent_mutation",
                            "Active credential disappeared during account switch",
                        ))
                    }
                }
                restore
            };
            if let Some((before, after)) = update {
                self.publish_workspace(before, after, replace_credential)?;
            }
            let restarted = self.restart(request, wait)?;
            let origin = match self.live {
                LiveState::Present { identity, .. } => Some(identity.email.clone()),
                _ => None,
            };
            let mut outcome = SwitchOutcome {
                committed: true,
                source,
                operation_id,
                origin,
                target: target.map(|t| t.identity.email.clone()),
                origin_auth_sha: self.original.as_deref().map(raw_digest),
                workspace_migrated: self.undo.workspace.is_some(),
                desktop_was_running: self.running,
                desktop_restarted: restarted,
                recovery_file: self.recovery_path.clone(),
                workspace_recovery_file: self.workspace_backup.clone(),
                journal_path: self.journal_path.clone(),
                ..Default::default()
            };
            if let (Some(request), Some(target)) = (request, target) {
                self.commit(request, target, turns, &mut outcome)?;
            } else {
                self.record("committed")?;
            }
            Ok(outcome)
        })();
        result.map_err(|failure| self.rollback(failure, wait, replace_credential))
    }

    fn backup_auth(&mut self) -> Result<(), SwitchFailure> {
        let host = self.host;
        if let Some(raw) = &self.original {
            let id = nx_vault::random_hex(32);
            let path = host
                .store
                .recovery_dir()
                .join(format!("{AUTH_RECOVERY_PREFIX}{id}.json"));
            self.journal.hashes.insert("backup_id".into(), id);
            host.io
                .assert_safe(&path)
                .map_err(|e| SwitchFailure::new("reparse_point", e))?;
            host.save_recovery(&path, raw)?;
            self.recovery_path = Some(path);
            self.journal.set_hash("recovery", Some(raw));
            self.record("backup_written")?;
        }
        Ok(())
    }
    fn capture<'r>(
        &self,
        request: &'r SwitchRequest,
        target_identity: Option<&CredentialIdentity>,
    ) -> Result<Handoff<'r>, SwitchFailure> {
        let host = self.host;
        let desktop_was_running = self.running;
        let live_state = self.live;
        let baseline_sha = &self.baseline;
        // Prove the current runtime before stopping it. Thread creation
        // metadata survives transfers between Orca and the desktop.
        #[cfg(windows)]
        let limit_trigger = if request.kind == SwitchKind::AutoLimit {
            request
                .events
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find(|row| {
                    row.str_at("desktop_proof") == Some("submission_process_v1")
                        || row.str_at("orca_proof") == Some("live_system_v1")
                        || row.str_at("route") == Some("cli")
                })
        } else {
            None
        };
        #[cfg(not(windows))]
        let limit_trigger: Option<&Json> = None;
        let desktop_trigger =
            limit_trigger.is_some_and(|row| row.str_at("route") == Some("desktop"));
        let cli_trigger = limit_trigger.is_some_and(|row| row.str_at("route") == Some("cli"));
        let mut capture_audit = crate::desktop_resume::CaptureAudit::default();
        if let LiveState::Present { identity, .. } = live_state {
            capture_audit.pin(&identity.email, &identity.account_key);
        }
        let mut desktop_turns = if desktop_was_running
            && !request.kind.user_requested()
            && (request.task_continuation || desktop_trigger)
            && request.kind != SwitchKind::Park
        {
            crate::desktop_resume::capture_audited(
                request.live_handoff(),
                host.store,
                host.process,
                host.clock.now_unix(),
                baseline_sha,
                &mut capture_audit,
            )
        } else {
            Vec::new()
        };
        let cli_turns =
            if (request.task_continuation || cli_trigger) && request.kind != SwitchKind::Park {
                crate::codex_cli_resume::capture(
                    host.store,
                    host.clock.now_unix(),
                    baseline_sha,
                    request.cli_processes.as_deref(),
                )
            } else {
                Vec::new()
            };
        #[cfg(windows)]
        if let Some(trigger) = limit_trigger {
            let now = host.clock.now_unix();
            let ledger = ContinuationStore::open(host.store.data_dir(), now as f64)
                .map_err(|_| SwitchFailure::new("continuation_store_failed", "无法确认接续记录"))?;
            if ledger.blocked
                || ledger.consumed(trigger)
                || !(if trigger.str_at("orca_proof") == Some("live_system_v1") {
                    crate::OrcaRead::system()
                        .with_store_dir(host.store.data_dir())
                        .orca_limit_trigger(
                            host.store.codex_home(),
                            &ledger,
                            now,
                            &baseline_sha,
                            trigger.str_at("session"),
                        )
                        .as_ref()
                        == Some(trigger)
                } else if cli_trigger {
                    crate::codex_cli_resume::is_limit_proof(trigger) && cli_turns.contains(trigger)
                } else {
                    desktop_turns.iter().any(|row| {
                        row.as_object().is_some_and(|fields| {
                            fields.iter().all(|(key, value)| {
                                key == "detected_at"
                                    || key == "origin_auth_sha"
                                        && trigger.str_at("origin_account_key")
                                            == row.str_at("origin_account_key")
                                    || trigger.get(key) == Some(value)
                            })
                        })
                    })
                })
                || !crate::desktop_resume::switch_idle(
                    host.store.codex_home(),
                    now,
                    host.process,
                    trigger,
                )
            {
                return Err(SwitchFailure::new(
                    "trigger_changed",
                    "原轮次已变化或仍有任务运行",
                ));
            }
        }
        let mut pending_owners = Vec::new();
        if desktop_was_running {
            if request.kind.user_requested() {
                desktop_turns = crate::desktop_resume::manual_capture(
                    host.store,
                    host.process,
                    host.clock,
                    baseline_sha,
                    request.task_continuation,
                    &mut capture_audit,
                )
                .ok_or_else(|| {
                    SwitchFailure::new("desktop_busy", "无法确认桌面任务，已取消切换")
                })?;
            }
            let now = host.clock.now_unix();
            if !request.kind.user_requested() {
                crate::desktop_resume::before_stop(
                    host.store.codex_home(),
                    &mut desktop_turns,
                    now,
                );
            }
            #[cfg(windows)]
            let handoff = request.live_handoff()
                && crate::desktop_resume::same_handoff(&desktop_turns, &request.zero_turns)
                && nx_vault::settings::read_state(&host.store.state_path())
                    .ok()
                    .map(|doc| nx_vault::settings::settings_from_state(&doc))
                    .is_some_and(|settings| {
                        settings.bool_at("task_continuation") != Some(false)
                            && settings.bool_at("auto_relay") == Some(true)
                            && (!request.balance
                                || nx_vault::settings::RelayPolicy::enabled(&settings).is_some())
                            && crate::desktop_resume::resumable_zero(
                                host.store,
                                now,
                                &desktop_turns,
                                &settings,
                            )
                    });
            #[cfg(not(windows))]
            let handoff = false;
            if !request.kind.user_requested()
                && !handoff
                && (request.balance && request.live_handoff()
                    || !host
                        .process
                        .can_stop_desktop(host.store.codex_home(), host.clock.now_unix()))
            {
                return Err(SwitchFailure::new(
                    "desktop_busy",
                    "桌面端出现新任务，已取消切换",
                ));
            }
            if handoff {
                for row in &mut desktop_turns {
                    if row.str_at("failure_kind") == Some("manual_restart") {
                        row.set("zero_handoff", true.into());
                    }
                }
            }
            if let Some(identity) = target_identity.filter(|_| request.task_continuation) {
                crate::desktop_resume::pending_turn::save(
                    &host.store.data_dir().join("pending-desktop-turns.json"),
                    &desktop_turns,
                    &switch_identity_hash(identity),
                    now,
                )
                .map_err(|_| {
                    SwitchFailure::new("continuation_store_failed", "pending turns unavailable")
                })?;
            }
            if !request.has_budget(host.clock.now_unix()) {
                return Err(SwitchFailure::new("quota_expired", "额度确认已过期"));
            }
            pending_owners = capture_audit
                .pending(host.process, host.clock.now_unix())
                .ok_or_else(|| {
                    SwitchFailure::new("desktop_busy", "无法确认桌面任务归属，已取消切换")
                })?;
        }
        Ok(Handoff {
            trigger: limit_trigger,
            desktop_turns,
            cli_turns,
            pending_owners,
            capture_audit,
            orca_turns: vec![],
        })
    }
    fn stop(
        &mut self,
        check: DesktopExitCheck,
        request: Option<&SwitchRequest>,
        wait: u64,
    ) -> Result<(), SwitchFailure> {
        let host = self.host;
        if let Some(r) = request {
            host.report(SwitchStage::StoppingDesktop);
            r.mark_timing("desktop_stop_started");
        } else if !host
            .process
            .can_stop_desktop(host.store.codex_home(), host.clock.now_unix())
        {
            return Err(SwitchFailure::new(
                "desktop_busy",
                "桌面端仍有任务运行或无法确认空闲",
            ));
        }
        if let Err(e) = host.stop_writers(check) {
            if let Some(r) = request {
                r.mark_timing("desktop_stop_failed");
            }
            return Err(host.stop_failure(e, wait));
        }
        self.undo.desktop = true;
        if let Some(r) = request {
            r.mark_timing("desktop_stopped");
        }
        self.record("writers_stopped")
    }
    fn snapshot(&mut self) -> Result<(), SwitchFailure> {
        let host = self.host;
        let live_state = self.live;
        // Save exactly the locked source used by the publication CAS.
        let fresh = host
            .read_live_state()
            .map_err(|(code, msg)| SwitchFailure::new(code, msg))?;
        let changed = || SwitchFailure::new("concurrent_mutation", "当前账号身份已变化");
        self.original = match (live_state, fresh) {
            (LiveState::Missing, LiveState::Missing) => None,
            (
                LiveState::Present { identity: old, .. },
                LiveState::Present { identity, raw, .. },
            ) if old.email.eq_ignore_ascii_case(&identity.email)
                && old.account_id == identity.account_id
                && old.account_key == identity.account_key =>
            {
                host.report(SwitchStage::SavingCredential);
                let snapshot = |e| SwitchFailure::new("snapshot_failed", e);
                host.io
                    .write_snapshot(host.store, &identity.email, &raw)
                    .map_err(snapshot)?;
                if host
                    .io
                    .read_snapshot(host.store, &identity.email)
                    .map_err(snapshot)?
                    != raw
                {
                    return Err(snapshot("账号快照回读不一致".into()));
                }
                self.journal.set_hash("snapshot", Some(&raw));
                self.record("snapshot_saved")?;
                if Some(&raw) != self.original.as_ref() {
                    let path = self.recovery_path.as_ref().ok_or_else(changed)?;
                    host.save_recovery(path, &raw)?;
                    self.journal.set_hash("recovery", Some(&raw));
                    self.record("recovery_refreshed")?;
                }
                Some(raw)
            }
            _ => return Err(changed()),
        };

        Ok(())
    }
    fn published(&mut self, raw: Option<&[u8]>) -> Result<(), SwitchFailure> {
        self.undo.live = Some(raw.map(<[u8]>::to_vec));
        self.journal.set_hash("live_after", raw);
        self.record(if raw.is_some() {
            "live_replaced"
        } else {
            "parked"
        })
    }
    fn publish_auth(
        &mut self,
        request: &SwitchRequest,
        target: Option<&TargetCredential>,
        turns: &mut Handoff,
    ) -> Result<(), SwitchFailure> {
        let host = self.host;
        let baseline_sha = self.baseline.clone();
        let desktop_was_running = self.running;
        let limit_trigger = turns.trigger;
        let cli_trigger = limit_trigger.is_some_and(|row| row.str_at("route") == Some("cli"));
        #[cfg(windows)]
        let orca_turns = if request.task_continuation && request.kind != SwitchKind::Park {
            let now = host.clock.now_unix();
            ContinuationStore::open(host.store.data_dir(), now as f64)
                .map(|ledger| {
                    crate::OrcaRead::system()
                        .with_store_dir(host.store.data_dir())
                        .affected_limit_turns(host.store.codex_home(), &ledger, now, &baseline_sha)
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        #[cfg(not(windows))]
        let orca_turns = Vec::new();

        turns.orca_turns = orca_turns;
        // Park moves live out only after the verified backup.
        if request.kind == SwitchKind::Park {
            if let Err(error) = host.verify_writers_stopped(desktop_was_running) {
                return Err(SwitchFailure::new("concurrent_mutation", error));
            }
            if let Some(raw) = self.original.as_ref() {
                if let Err(error) = host.io.park_remove_live(host.store, raw) {
                    return Err(SwitchFailure::new("concurrent_mutation", error));
                }
                self.published(None)?;
            }
        } else if let Some(target) = target {
            host.report(SwitchStage::ReplacingCredential);
            self.journal
                .set_hash("origin_auth", self.original.as_deref());
            self.journal.save_times("live_times", self.live_times);
            self.journal
                .set_hash("replacement", Some(&target.plaintext));
            self.record("publish_pending")?;
            // Stage private temp in the same directory, re-check the
            // previous bytes/preconditions, publish and verify identity.
            let live_parent = host
                .store
                .auth_path()
                .parent()
                .unwrap_or(host.store.codex_home());
            let temp = match host.io.stage_temp(live_parent, &target.plaintext, None) {
                Ok(temp) => temp,
                Err(error) => return Err(SwitchFailure::new("publish_failed", error)),
            };
            let mut before_publish = || -> Result<(), PublishError> {
                if cli_trigger {
                    let generation = limit_trigger
                        .and_then(|row| row.int_at("origin_auth_mtime_ns"))
                        .and_then(|stamp| u64::try_from(stamp).ok());
                    if !credential_facts(host.store.auth_path()).is_some_and(|auth| {
                        auth.digest == baseline_sha && Some(auth.mtime_ns) == generation
                    }) {
                        return Err(PublishError::Changed);
                    }
                }
                if !desktop_was_running && !request.has_budget(host.clock.now_unix()) {
                    return Err(PublishError::Expired);
                }
                if !matches!(host.io.read_raw(&target.path)?,FileRead::Present(raw) if raw_digest(&raw)==target.raw_file_sha)
                {
                    return Err(PublishError::Changed);
                }
                host.verify_writers_stopped(desktop_was_running)
                    .map_err(|_| PublishError::Changed)
            };
            let expected = self.original.as_deref();
            if let Err(error) =
                host.io
                    .publish_temp(&temp, host.store.auth_path(), expected, &mut before_publish)
            {
                if matches!(error, PublishError::Published(_)) {
                    let _ = self.published(Some(&target.plaintext));
                }
                host.io.remove_temp(&temp);
                return Err(error.failure("publish_failed"));
            }
            self.published(Some(&target.plaintext))?;
            host.report(SwitchStage::VerifyingCredential);
            // The target bytes were already parsed and identity checked.
            let readback = host
                .io
                .read_live_readback(host.store)
                .map_err(|e| SwitchFailure::new("readback_failed", e))?;
            if readback != target.plaintext {
                return Err(SwitchFailure::new(
                    "readback_failed",
                    "Credential file verification failed".to_owned(),
                ));
            }
            request.mark_timing("credentials_verified");
            self.record("live_verified")?;
        }

        Ok(())
    }
    fn check_backup_path(&self) -> Result<PathBuf, SwitchFailure> {
        let path = self.host.store.recovery_dir().join(WORKSPACE_RECOVERY_FILE);
        self.host
            .io
            .assert_safe(&path)
            .map_err(|e| SwitchFailure::new("reparse_point", e))?;
        Ok(path)
    }
    fn workspace_hashes(&mut self, before: &[u8], after: &[u8]) {
        self.journal.set_hash("workspace_before", Some(before));
        self.journal.set_hash("workspace_after", Some(after));
    }
    fn publish_workspace(
        &mut self,
        before: Vec<u8>,
        after: Vec<u8>,
        replace_credential: bool,
    ) -> Result<(), SwitchFailure> {
        let host = self.host;
        host.report(SwitchStage::RestoringProjects);
        let checked;
        let path = match &self.workspace_backup {
            Some(path) => path,
            None => {
                checked = self.check_backup_path()?;
                &checked
            }
        };
        let fail = |e| SwitchFailure::new("workspace_backup_failed", e);
        host.io
            .write_workspace_backup(host.store, path, &before)
            .map_err(fail)?;
        if host
            .io
            .read_workspace_backup(host.store, path)
            .map_err(fail)?
            != before
        {
            return Err(fail("workspace recovery verification failed".into()));
        }
        if replace_credential {
            self.workspace_backup = Some(path.clone());
            self.workspace_times = host.io.file_times(self.workspace).ok();
            self.journal
                .save_times("workspace_times", self.workspace_times);
            self.workspace_hashes(&before, &after);
        }
        self.record("workspace_backed_up")?;
        let result =
            host.io
                .replace_workspace(host.store, self.workspace, &after, &before, &mut || {
                    if replace_credential {
                        Ok(())
                    } else {
                        host.verify_writers_stopped(self.running)
                            .map_err(|_| PublishError::Changed)
                    }
                });
        if result.is_ok()
            || matches!(host.io.read_raw(self.workspace),Ok(FileRead::Present(ref raw)) if raw==&after)
        {
            self.undo.workspace = Some((raw_digest(&before), after));
            if result.is_ok() {
                self.record("workspace_replaced")?;
            } else if replace_credential {
                let _ = self.record("workspace_replaced");
            }
        }
        result.map_err(|e| e.failure("workspace_replace_failed"))
    }
    fn restart(
        &mut self,
        request: Option<&SwitchRequest>,
        wait: u64,
    ) -> Result<bool, SwitchFailure> {
        if !self.undo.desktop {
            if let Some(r) = request {
                r.mark_timing("window_not_required");
            }
            return Ok(false);
        }
        self.host.report(SwitchStage::RestartingDesktop);
        self.record("desktop_restart")?;
        let result = self
            .host
            .restart_desktop(wait, request.and_then(|r| r.timing.as_ref()));
        if request.is_none() {
            result.map(|_| true)
        } else {
            Ok(result.is_ok())
        }
    }
    fn commit(
        &mut self,
        request: &SwitchRequest,
        target: &TargetCredential,
        turns: Handoff,
        outcome: &mut SwitchOutcome,
    ) -> Result<(), SwitchFailure> {
        let host = self.host;
        let Handoff {
            mut desktop_turns,
            mut cli_turns,
            orca_turns,
            mut pending_owners,
            capture_audit,
            ..
        } = turns;
        let live_state = self.live;
        let baseline_sha = self.baseline.clone();
        let operation_id = outcome.operation_id.as_deref().unwrap();
        let source = &outcome.source;
        let desktop_restarted = outcome.desktop_restarted;
        let origin_for_commit = outcome
            .origin
            .clone()
            .unwrap_or_else(|| MISSING_AUTH_ORIGIN.to_owned());
        let observed_live = || match host.io.read_raw(host.store.auth_path()) {
            Ok(FileRead::Present(raw)) => Some(raw),
            _ => None,
        };
        let live_facts = match credential_facts(host.store.auth_path()) {
            Some(facts) => facts,
            None => {
                self.rejected = observed_live();
                return Err(SwitchFailure::new(
                    "commit_failed",
                    "切换后未确认目标凭据".to_owned(),
                ));
            }
        };
        if live_facts.content != target.content_sha {
            let rotated = match observed_live() {
                Some(raw)
                    if raw_digest(&raw) == live_facts.digest
                        && credential_identity(&raw).is_ok_and(|actual| {
                            switch_identity_hash(&actual) == switch_identity_hash(&target.identity)
                        })
                        && (crate::vault_store::credential_fingerprint(&raw)
                            .ok()
                            .zip(crate::vault_store::credential_fingerprint(&target.plaintext).ok())
                            .is_some_and(|(actual, expected)| actual == expected)
                            || host
                                .verify_rotation
                                .and_then(|verify| verify(&target.identity, &raw))
                                .unwrap_or_else(|| {
                                    target
                                        .identity
                                        .subject
                                        .as_deref()
                                        .is_some_and(|sub| !sub.is_empty())
                                        && credential_identity(&raw).is_ok_and(|actual| {
                                            actual.subject == target.identity.subject
                                        })
                                        && crate::vault_store::strict_login_identity(&raw).is_ok()
                                }))
                        && host
                            .store
                            .raw_fingerprint(host.store.auth_path())
                            .as_deref()
                            == Some(live_facts.digest.as_str()) =>
                {
                    raw
                }
                rejected => {
                    self.rejected = rejected;
                    return Err(SwitchFailure::new("commit_failed", "切换后未确认目标凭据"));
                }
            };
            // The desktop can refresh the target credentials as it starts.
            // Keep the latest verified bytes as the rollback fence.
            self.journal.set_hash("live_after", Some(&rotated));
            self.undo.live = Some(Some(rotated));
        }
        self.journal.hashes.insert(
            "target_identity".to_owned(),
            switch_identity_hash(&target.identity),
        );
        self.journal
            .set_hash("operation", Some(operation_id.as_bytes()));

        let wanted_key = target.identity.account_key.clone();
        let continuation_dir = request
            .continuation_dir
            .clone()
            .unwrap_or_else(|| host.store.data_dir().to_path_buf());
        let now = host.clock.now_unix() as f64;
        let started = self.started;
        let mut store = match ContinuationStore::open(&continuation_dir, now) {
            Ok(store) => store,
            Err(error) => {
                return Err(SwitchFailure::new(
                    "continuation_store_failed",
                    error.to_string(),
                ))
            }
        };
        // Retain the previous publication's link across token rotation
        // only when both the email and the workspace-bound key match.
        let prior = nx_continuation::SwitchFact::from_switches(&store.data);
        let before_sha = prior
            .last()
            .filter(|fact| match live_state {
                LiveState::Present { identity, .. } => {
                    fact.target.eq_ignore_ascii_case(&identity.email)
                        && fact.expected_account_key == identity.account_key
                }
                LiveState::Missing => false,
            })
            .map_or_else(|| baseline_sha.clone(), |f| f.target_auth_sha.clone());
        self.journal
            .hashes
            .insert("commit_origin".to_owned(), before_sha.clone());
        let switches = switch_history_digest(&store.data)
            .filter(|_| !store.is_blocked())
            .ok_or_else(|| SwitchFailure::new("continuation_store_failed", "无法确认接续记录"))?;
        self.journal
            .hashes
            .insert("switches_before".to_owned(), switches);
        self.record("commit_pending")?;
        let events = request.events.as_deref().unwrap_or(&[]);
        let source_events = request.source_events.as_deref();
        let pending = host.store.data_dir().join("pending-desktop-turns.json");
        if request.task_continuation {
            crate::desktop_resume::pending_turn::recover(
                &pending,
                host.store.codex_home(),
                &mut desktop_turns,
                &baseline_sha,
                &switch_identity_hash(&target.identity),
                now as i64,
            );
        }

        for row in cli_turns
            .iter_mut()
            .chain(pending_owners.iter_mut())
            .chain(desktop_turns.iter_mut())
        {
            if row.str_at("origin_auth_sha") == Some(&baseline_sha) {
                row.set("origin_auth_sha", before_sha.as_str().into());
            }
        }
        let commit = store.transaction(now, |store| {
            let legacy = store
                .data
                .get("legacy")
                .cloned()
                .unwrap_or(Json::Array(Vec::new()));
            let mut data = std::mem::replace(&mut store.data, Json::object([("legacy", legacy)]));
            let result = {
                let input = CommitInput {
                    origin: &origin_for_commit,
                    target: &target.identity.email,
                    source,
                    before_auth_sha: &before_sha,
                    expected_content_sha: Some(&live_facts.content),
                    live: Some(&live_facts),
                    wanted_account_key: Some(&wanted_key),
                    events: Some(events),
                    source_events,
                    balance: request.balance,
                    switch_started_at: Some(started),
                    enabled: request.task_continuation,
                    operation_id,
                    now,
                    consumed: &|row| store.consumed(row),
                };
                apply_commit(&mut data, &input).map(|result| {
                    crate::resume_dispatch::bind_orca_limit_turns(
                        &mut data,
                        &orca_turns,
                        &result.fact,
                        now,
                        store,
                    );
                    crate::desktop_resume::bind(&mut data, &cli_turns, &result.fact, now, store);
                    capture_audit.commit(
                        &mut data,
                        &desktop_turns,
                        &result.fact,
                        now,
                        desktop_restarted,
                    );
                    desktop_turns.extend(pending_owners);
                    crate::desktop_resume::bind(
                        &mut data,
                        &desktop_turns,
                        &result.fact,
                        now,
                        store,
                    );
                    result.fact
                })
            };
            store.data = data;
            result
        });
        let fact = match commit {
            Ok(fact) => {
                let _ = std::fs::remove_file(&pending);
                fact
            }
            Err(error) => return Err(SwitchFailure::new("commit_failed", error.to_string())),
        };
        if let Err(error) =
            update_journal(host.io, host.store, &mut self.journal, "committed", false)
        {
            // A durable continuation fact already exists. Leave the
            // verified target in place and retain the recovery fence.
            let mut failure = SwitchFailure::new("journal_failed", error);
            failure.recovery_needed = true;
            failure.rollback_complete = false;
            failure.journal_path = Some(self.journal_path.clone());
            return Err(failure);
        }
        outcome.origin = Some(origin_for_commit);
        outcome.commit_fence = Some(fact.commit_fence);
        outcome.target_auth_sha = Some(fact.target_auth_sha.clone());
        outcome.origin_auth_sha = Some(fact.origin_auth_sha.clone());
        outcome.fact = Some(fact);
        request.mark_timing("committed");

        Ok(())
    }
    fn rollback(
        mut self,
        mut failure: SwitchFailure,
        wait: u64,
        replace_credential: bool,
    ) -> SwitchFailure {
        let host = self.host;
        self.journal.remember(failure.code);
        if failure.recovery_needed {
            // A durable switch fact must be resolved through commit_pending.
            self.journal.recovery_needed = true;
            let _ = host.io.write_journal(host.store, &self.journal.to_json());
            return failure;
        }
        let mut failed = false;
        if self.undo.desktop || self.undo.live.is_some() || self.undo.workspace.is_some() {
            host.report(SwitchStage::RollingBack);
            if host.stop_for_rollback().is_err() {
                failed = true;
            } else {
                if let Some((digest, expected)) = self.undo.workspace.take() {
                    failure.rollback_order.push("workspace");
                    failed = !host
                        .io
                        .read_workspace_backup(host.store, self.workspace_backup.as_ref().unwrap())
                        .is_ok_and(|raw| {
                            raw_digest(&raw) == digest
                                && host
                                    .io
                                    .restore_workspace(
                                        self.workspace,
                                        &raw,
                                        &expected,
                                        self.workspace_times.unwrap_or_default(),
                                    )
                                    .is_ok()
                        });
                }
                if let Some(published) = self.undo.live.take() {
                    failure.rollback_order.push("live");
                    // Never advance the rejection fence during shutdown.
                    let rejected_secured = self.rejected.as_deref().is_none_or(|raw| {
                        let path = host
                            .store
                            .recovery_dir()
                            .join(format!("auth-rejected-{}.json", nx_vault::random_hex(16)));
                        host.verify_writers_stopped(self.running).is_ok()
                            && matches!(host.io.read_raw(host.store.auth_path()),
                                Ok(FileRead::Present(current)) if current == raw)
                            && host.io.assert_safe(&path).is_ok()
                            && host.io.write_recovery(host.store, &path, raw).is_ok()
                            && host
                                .io
                                .read_recovery(host.store, &path)
                                .is_ok_and(|saved| saved == raw)
                    });
                    let expected = self.rejected.as_deref().or(published.as_deref());
                    let backup_verified =
                        match (self.recovery_path.as_deref(), self.original.as_deref()) {
                            (Some(path), Some(raw)) => host
                                .io
                                .read_recovery(host.store, path)
                                .is_ok_and(|saved| saved == raw),
                            (None, None) => matches!(self.live, LiveState::Missing),
                            _ => false,
                        };
                    let rollback_ok = rejected_secured
                        && backup_verified
                        && host
                            .io
                            .restore_live(
                                host.store,
                                self.original.as_deref(),
                                expected,
                                self.live_times,
                            )
                            .is_ok();

                    failed |= !rollback_ok;
                }
                if self.undo.desktop && !failed {
                    failure.rollback_order.push("desktop");
                    if host.restart_desktop(wait, None).is_err() {
                        failure.code = "desktop_restore_pending";
                        failure.message = if replace_credential {
                            "切换未完成，请手动打开桌面端"
                        } else {
                            "项目恢复未完成，请手动打开桌面端"
                        }
                        .into();
                    }
                }
            }
        }
        if failed && failure.code != "stop_failed" {
            failure.code = "rollback_failed";
        }
        failure.recovery_needed = failed;
        failure.rollback_complete = !failed && failure.code != "stop_failed";
        failure.recovery_file = self.recovery_path;
        failure.workspace_recovery_file = self.workspace_backup;
        failure.journal_path = Some(self.journal_path);
        if update_journal(
            host.io,
            host.store,
            &mut self.journal,
            if failed {
                "recovery_needed"
            } else {
                "rolled_back"
            },
            failed,
        )
        .is_err()
        {
            failure.recovery_needed = true;
            failure.rollback_complete = false;
        }
        failure
    }
}

struct TargetCredential {
    path: PathBuf,
    raw_file_sha: String,
    plaintext: Vec<u8>,
    content_sha: String,
    identity: CredentialIdentity,
}

fn live_state_is_same_identity(live: &LiveState, target: &TargetCredential) -> bool {
    match live {
        LiveState::Missing => false,
        LiveState::Present { identity, .. } => {
            identity.email.eq_ignore_ascii_case(&target.identity.email)
                && identity.account_id == target.identity.account_id
                && identity.account_key == target.identity.account_key
        }
    }
}

/// Convenience entry point using the production file I/O implementation.
pub fn switch_account(
    store: &Store,
    process: &dyn ProcessPort,
    clock: &dyn Clock,
    request: &SwitchRequest,
) -> Result<SwitchOutcome, SwitchFailure> {
    AccountSwitch::desktop(store, process, clock).execute(request)
}

/// Restore the current owner's layout without publishing a credential or switch fact.
pub fn restore_projects(
    store: &Store,
    process: &dyn ProcessPort,
    clock: &dyn Clock,
    io: &dyn SwitchIo,
) -> Result<SwitchOutcome, SwitchFailure> {
    let journal_path = store.data_dir().join(SWITCH_JOURNAL_FILE);
    let owner_switch = AccountSwitch::new(store, process, clock, io);
    let _lock = owner_switch.prepare_lock(&journal_path, true)?;
    owner_switch.ensure_no_pending_journal(&journal_path)?;

    let fail = |code, message: String| {
        let mut e = SwitchFailure::new(code, message);
        e.journal_path = Some(journal_path.clone());
        e
    };
    let live = owner_switch
        .read_live_state()
        .map_err(|(c, m)| fail(c, m))?;
    let LiveState::Present { raw, identity, .. } = &live else {
        return Err(fail("live_missing", "当前账号凭据不存在".into()));
    };
    let workspace = store.codex_home().join(WORKSPACE_STATE_FILE);
    io.assert_safe(&workspace)
        .map_err(|e| fail("reparse_point", e))?;

    let noop = || restore_noop_outcome(&identity.email, journal_path.clone(), raw);
    let FileRead::Present(before) = io
        .read_raw(&workspace)
        .map_err(|e| fail("workspace_unreadable", e))?
    else {
        return Ok(noop());
    };
    let Some(update) = AccountSwitch::workspace_update(before, identity, true)
        .map_err(|e| fail("workspace_not_migratable", e))?
    else {
        return Ok(noop());
    };
    let writers = owner_switch
        .pin_writers()
        .map_err(|e| fail("process_unavailable", e))?;
    SwitchTxn::new(&owner_switch, &live, &workspace, writers.is_some())
        .run(SwitchPlan::Projects(update), writers)
}

fn restore_noop_outcome(email: &str, journal_path: PathBuf, live_raw: &[u8]) -> SwitchOutcome {
    SwitchOutcome {
        already_current: true,
        source: "restore-projects".to_owned(),
        origin: Some(email.to_owned()),
        origin_auth_sha: Some(raw_digest(live_raw)),
        journal_path,
        ..Default::default()
    }
}

/// Build the exact `SwitchFact` JSON emitted by a committed switch.
pub fn outcome_fact(outcome: &SwitchOutcome) -> Option<Json> {
    let origin = outcome.origin.clone()?;
    let target = outcome.target.clone()?;
    let origin_sha = outcome.origin_auth_sha.clone()?;
    let target_sha = outcome.target_auth_sha.clone()?;
    Some(Json::object([
        ("origin", Json::from(origin)),
        ("target", Json::from(target)),
        ("source", Json::from(outcome.source.clone())),
        ("origin_auth_sha", Json::from(origin_sha)),
        ("target_auth_sha", Json::from(target_sha)),
        (
            "switch_at",
            Json::Float(outcome.commit_fence.unwrap_or(0) as f64 / 1000.0),
        ),
        ("commit_fence", Json::Int(outcome.commit_fence.unwrap_or(0))),
    ]))
}

/// Internal helper reused by workspace tests and diagnostics.
pub fn migrate_workspace_document(
    raw: &[u8],
    target_owner: &str,
) -> Result<Option<Vec<u8>>, String> {
    let text = utf8_strip_bom(raw)?;
    let document = Json::parse(&text).map_err(|_| "Invalid desktop workspace state".to_owned())?;
    match workspace_update(&document, target_owner)? {
        None => Ok(None),
        Some(updated) => Ok(Some(
            updated
                .to_compact()
                .map_err(|_| "Invalid desktop workspace state".to_owned())?
                .into_bytes(),
        )),
    }
}

/// Hash/identity helper for tests and callers without exposing tokens.
pub fn identity_fingerprint(raw: &[u8]) -> Option<(String, String, String)> {
    let identity = credential_identity(raw).ok()?;
    Some((identity.email, identity.account_id, identity.account_key))
}

#[test]
fn recovery_retry_keeps_original_category_and_stage() {
    let mut j = CrashJournal::new();
    j.record("writers_stopped", false);
    j.remember("snapshot_failed");
    let saved = j.record("recovery_needed", true);
    let mut retry = CrashJournal::from_json(&saved).unwrap();
    retry.remember("stop_failed");
    assert_eq!(
        retry.record("recovery_cleared", false).get("first_failure"),
        saved.get("first_failure")
    );
    assert_eq!(retry.first_failure.str_at("stage"), Some("writers_stopped"));
    assert_eq!(
        retry.first_failure.str_at("category"),
        Some("snapshot_failed")
    );
    assert!(retry.first_failure.int_at("at").unwrap() > 0);
}
