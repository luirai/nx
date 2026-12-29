use super::{eligible, latest, same_target, Json, Path};
use nx_vault::{
    atomic::atomic_replace,
    credential::{decode_credential_bytes, encode_credential_bytes},
};

const TTL: i64 = 3600;
const MAX: usize = 64;

fn fresh(row: &Json, now: i64) -> bool {
    row.int_at("detected_at")
        .is_some_and(|t| (0..TTL).contains(&now.saturating_sub(t)))
}

fn load(path: &Path, now: i64) -> Vec<Json> {
    let read = || {
        let path = nx_vault::atomic::assert_safe_path(path).ok()?;
        if std::fs::metadata(&path).ok()?.len() > 524288 {
            return None;
        }
        let raw = std::fs::read(path).ok()?;
        let bytes = decode_credential_bytes(&raw).ok()?;
        // The vault decoder also accepts legacy plaintext. Never trust that here.
        if bytes == raw {
            return None;
        }
        let Json::Array(rows) = Json::parse_bytes(&bytes).ok()? else {
            return None;
        };
        Some(
            rows.into_iter()
                .filter(|r| fresh(r, now))
                .take(MAX)
                .collect(),
        )
    };
    read().unwrap_or_default()
}

fn merge(rows: &mut Vec<Json>, old: Vec<Json>) {
    for row in old {
        if rows.len() >= MAX {
            break;
        }
        if !rows
            .iter()
            .any(|r| r.get("thread_id") == row.get("thread_id"))
        {
            rows.push(row);
        }
    }
}

pub(crate) fn save(path: &Path, rows: &[Json], target_sha: &str, now: i64) -> Result<(), ()> {
    if rows.is_empty() {
        return Ok(());
    }
    if rows.len() > MAX || super::digest(target_sha).is_none() {
        return Err(());
    }
    let mut combined = rows.to_vec();
    // Only bind fresh captures. Previously sealed rows retain their original recipient.
    for row in &mut combined {
        row.set("target_identity_sha", target_sha.into());
    }
    merge(&mut combined, load(path, now));
    let bytes = Json::Array(combined).to_bytes().map_err(|_| ())?;
    let sealed = encode_credential_bytes(&bytes).map_err(|_| ())?;
    if sealed.len() > 524288 {
        return Err(());
    }
    atomic_replace(path, &sealed, true).map_err(|_| ())
}

pub(crate) fn recover(
    path: &Path,
    home: &Path,
    rows: &mut Vec<Json>,
    origin: &str,
    target_sha: &str,
    now: i64,
) {
    if super::digest(target_sha).is_none() {
        return;
    }
    let mut saved = load(path, now);
    saved.retain_mut(|row| {
        if row.str_at("origin_auth_sha") != Some(origin)
            || row.str_at("target_identity_sha") != Some(target_sha)
        {
            return false;
        }
        row.set("commit_fence", Json::Int(now.saturating_mul(1000)));
        let Some(id) = row.str_at("thread_id") else {
            return false;
        };
        let valid = same_target(home, id, row)
            && latest(home, id).is_some_and(|state| {
                eligible(row, &state)
                    && (state.1 != "interrupted"
                        || row
                            .int_at("stop_at")
                            .is_some_and(|at| state.3 <= at.saturating_add(30)))
            });
        row.remove("commit_fence");
        valid
    });
    merge(rows, saved);
}

#[cfg(all(test, windows))]
#[test]
fn pending_turn_survives_recovery_and_long_delay_once() {
    let path = std::env::temp_dir().join(nx_vault::random_hex(16));
    let row = Json::object([
        ("thread_id", "synthetic-thread".into()),
        ("detected_at", Json::Int(100)),
    ]);
    assert!(save(
        &path,
        std::slice::from_ref(&row),
        "two@example.invalid",
        100
    )
    .is_err());
    assert!(!path.exists());
    let target = nx_vault::sha256::digest_hex(b"two");
    save(&path, std::slice::from_ref(&row), &target, 100).unwrap();
    let mut row = row;
    row.set("target_identity_sha", target.into());
    assert!(!String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("synthetic-thread"));
    for at in [110, 401] {
        let mut rows = load(&path, at);
        merge(&mut rows, load(&path, at));
        assert_eq!(rows, vec![row.clone()]);
    }
    assert!(load(&path, 3700).is_empty());
    std::fs::remove_file(path).unwrap();
}
