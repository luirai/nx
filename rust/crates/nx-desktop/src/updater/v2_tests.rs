use super::*;
use crate::ports::HttpResponse;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use std::{
    fs,
    sync::{atomic::AtomicI64, Mutex},
    time::Instant,
};

#[test]
fn production_trust_has_distinct_keys_and_the_primary_repository() {
    let config: Trust = parse(include_bytes!("public-trust.json")).unwrap();
    assert_eq!(config.repository_id, Some(1515462547));
    assert_eq!((config.threshold, config.roots.len()), (2, 3));
    assert_eq!(config.release.len(), 1);
    let mut seen = BTreeSet::new();
    for (kid, value) in config.roots.iter().chain(&config.release) {
        let bytes: [u8; 32] = decode(value).unwrap().try_into().unwrap();
        assert!(!kid.is_empty() && seen.insert(bytes));
        assert!(!VerifyingKey::from_bytes(&bytes).unwrap().is_weak());
    }
    if option_env!("NX_UPDATE_TRUST").is_none() {
        let embedded = Trust::embedded().unwrap();
        assert_eq!(embedded.repository_id, config.repository_id);
        assert_eq!(embedded.threshold, config.threshold);
        assert_eq!(embedded.roots, config.roots);
        assert_eq!(embedded.release, config.release);
    }
}

fn key(root: bool) -> SigningKey {
    // Test fixtures only, never embedded in the release.
    SigningKey::from_bytes(&[if root { 11 } else { 12 }; 32])
}
fn trust() -> Trust {
    let keys = |root| {
        BTreeMap::from([(
            "test".to_owned(),
            B64.encode(key(root).verifying_key().as_bytes()),
        )])
    };
    Trust {
        roots: keys(true),
        release: keys(false),
        threshold: 1,
        repository_id: None,
    }
}
fn signed(bytes: &[u8], root: bool) -> Vec<u8> {
    let sig = key(root).sign(&[DOMAIN, bytes].concat());
    json!({"payload":B64.encode(bytes),"signatures":[{"kid":"test","sig":B64.encode(sig.to_bytes())}]}).to_string().into_bytes()
}
fn manifest() -> Value {
    json!({"schema":2,"product_id":"nx.desktop.windows","channel":"stable",
 "issued_at":"2020-01-01T00:00:00Z","expires_at":"2099-01-01T00:00:00Z",
 "manifest_seq":9,"min_updater":2,"display_version":"0.1.8","release_epoch":2,"build_number":9,
 "github":{"repository_id":OLD,"tag":"v0.1.8"},
 "artifacts":[{"platform":"windows-x86_64","asset_name":"asset.exe","target_name":"nx.exe","sha256":"a".repeat(64),"size":1024,"urls":[]}]})
}
fn verify(raw: Vec<u8>) -> Result<Verified> {
    Verified::verify(raw, &trust(), &OriginPolicy::default(), now())
}
fn document(m: &Value) -> Vec<u8> {
    signed(m.to_string().as_bytes(), false)
}

pub(in crate::updater) fn signed_candidate(
    name: &str,
    build: &ReleaseIdentity,
    fill: u8,
) -> (Vec<u8>, impl Fn(&Path) -> Result<()>) {
    let mut bytes = vec![fill; 1024];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&128u32.to_le_bytes());
    bytes[128..134].copy_from_slice(b"PE\0\0\x64\x86");
    let marker: Vec<_> = format!(
        "nx.desktop.windows/{}/{}/{}\0",
        build.display_version, build.release_epoch, build.build_number
    )
    .encode_utf16()
    .flat_map(u16::to_le_bytes)
    .collect();
    bytes[256..256 + marker.len()].copy_from_slice(&marker);
    let mut m = manifest();
    m["display_version"] = json!(build.display_version);
    m["release_epoch"] = json!(build.release_epoch);
    m["build_number"] = json!(build.build_number);
    m["manifest_seq"] = json!(build.build_number);
    m["github"]["tag"] = json!(format!("v{}", build.display_version));
    m["artifacts"][0]["target_name"] = json!(name);
    m["artifacts"][0]["sha256"] = json!(sha256::digest_hex(&bytes));
    let envelope = document(&m);
    let verified = verify(envelope.clone()).unwrap();
    verified.verify_pe(&bytes).unwrap();
    (bytes, move |path| {
        let checked = verify(envelope.clone())?;
        require(verified.same(&checked))?;
        checked.verify_pe(&read(path, BINARY_LIMIT)?)
    })
}

#[test]
fn strict_raw_bytes_roles_limits_and_fields() {
    let m = manifest();
    let pretty = serde_json::to_vec_pretty(&m).unwrap();
    let raw = signed(&pretty, false);
    verify(raw.clone()).unwrap();
    let mut forged: Value = parse(&raw).unwrap();
    forged["payload"] = json!(B64.encode(m.to_string()));
    assert!(verify(forged.to_string().into_bytes()).is_err());
    assert!(verify(signed(&pretty, true)).is_err());
    assert!(verify(vec![b' '; LIMIT + 1]).is_err());
    assert!(verify(
        String::from_utf8(raw)
            .unwrap()
            .replacen('{', r#"{"payload":"x","#, 1)
            .into_bytes()
    )
    .is_err());
    let duplicate = m.to_string().replacen('{', r#"{"schema":2,"#, 1);
    assert!(verify(signed(duplicate.as_bytes(), false)).is_err());
    for (field, value) in [
        ("expires_at", json!("2021-01-01T00:00:00Z")),
        ("issued_at", json!("2098-01-01T00:00:00Z")),
        ("channel", json!("beta")),
        ("product_id", json!("other")),
        ("schema", json!(1)),
        ("min_updater", json!(3)),
        ("manifest_seq", json!(0)),
        ("build_number", json!(MAX + 1)),
        ("release_epoch", json!(1.5)),
        ("extra", json!(vec![0; 129])),
    ] {
        let mut bad = m.clone();
        bad[field] = value;
        assert!(verify(document(&bad)).is_err(), "{field}");
    }
    for field in ["release_epoch", "build_number", "manifest_seq"] {
        let mut bad = m.clone();
        bad.as_object_mut().unwrap().remove(field);
        assert!(verify(document(&bad)).is_err());
    }
    for name in [
        "../nx.exe",
        "C:\\nx.exe",
        "nx:ads.exe",
        "aux.exe",
        "COM1.log.exe",
        "x.exe ",
        ".exe",
        "a/b.exe",
        "nul.exe",
    ] {
        let mut bad = m.clone();
        bad["artifacts"][0]["target_name"] = json!(name);
        assert!(verify(document(&bad)).is_err(), "{name}");
    }
    let mut bad = m.clone();
    bad["artifacts"][0]["platform"] = json!("windows-arm64");
    assert!(verify(document(&bad)).is_err());
    bad["artifacts"] = json!([m["artifacts"][0], m["artifacts"][0]]);
    assert!(verify(document(&bad)).is_err());
    let mut ok = m;
    ok["artifacts"][0]["target_name"] = json!("ChatGPTnx.exe");
    verify(document(&ok)).unwrap();
}
#[derive(Default)]
struct Fake {
    responses: BTreeMap<String, HttpResponse>,
    calls: Mutex<Vec<String>>,
}
impl Fake {
    fn add(&mut self, url: &str, status: u16, body: Vec<u8>) {
        self.responses.insert(
            url.into(),
            HttpResponse {
                status,
                headers: vec![],
                body,
            },
        );
    }
    fn listing(&mut self, id: u64, name: &str, file: &str, bytes: Vec<u8>) {
        let url = format!("https://github.com/{name}/releases/download/v0.1.8/{file}");
        let listing = json!({"url":format!("https://api.github.com/repos/{name}/releases/8"),"id":8,"tag_name":"v0.1.8","draft":false,"prerelease":false,"assets":[{"name":file,"size":bytes.len(),"state":"uploaded","browser_download_url":url}]});
        self.add(
            &format!("https://api.github.com/repositories/{id}/releases/latest"),
            200,
            listing.to_string().into_bytes(),
        );
        self.add(&url, 200, bytes);
    }
}
impl UpdateTransport for Fake {
    fn get(
        &self,
        _: &OriginPolicy,
        url: &str,
        _: usize,
        _: Instant,
        _: &AtomicBool,
        _: DownloadProgress<'_>,
        _: Option<&Image>,
    ) -> Result<HttpResponse> {
        self.calls.lock().unwrap().push(url.into());
        let r = self.responses.get(url).ok_or_else(|| err("offline"))?;
        Ok(HttpResponse {
            status: r.status,
            headers: r.headers.clone(),
            body: r.body.clone(),
        })
    }
}
struct Install(PathBuf);
impl Install {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(nx_vault::random_hex(16));
        fs::create_dir(&dir).unwrap();
        let exe = dir.join("ChatGPTnx.exe");
        fs::write(&exe, b"local").unwrap();
        Self(exe)
    }
    fn run(&self, f: &Fake) -> Result<Release> {
        discovery::run(
            f,
            &self.0,
            &AtomicBool::new(false),
            &trust(),
            &AtomicI64::new(0),
        )
    }
}
impl Drop for Install {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap()
    }
}
// Discovery needs a newer build even when the local release advances.
fn next_manifest() -> Value {
    let mut m = manifest();
    m["build_number"] = json!(ReleaseIdentity::local().build_number + 1);
    m
}

const PRIMARY: &str = "https://nx.lumierex.cn/releases/latest.json";
const UPDATE: &str = "nx-update-v2.json";
#[test]
fn offline_primary_owner_rename_and_signed_migration() {
    let install = Install::new();
    let mut f = Fake::default();
    let mut m = next_manifest();
    for name in ["new-owner/ChatGPTnx", "new-owner/renamed"] {
        f.listing(OLD, name, UPDATE, document(&m));
        assert!(install.run(&f).unwrap().available);
    }
    let src = json!({"schema":2,"product_id":"nx.desktop.windows","channel":"stable","issued_at":"2020-01-01T00:00:00Z","expires_at":"2099-01-01T00:00:00Z","source_seq":3,"repository_id":55,"hosts":["cdn.example.org"]});
    f.listing(
        OLD,
        "new-owner/bridge",
        "nx-discovery-v2.json",
        signed(src.to_string().as_bytes(), false),
    );
    assert!(install.run(&f).is_err());
    f.listing(
        OLD,
        "new-owner/bridge",
        "nx-discovery-v2.json",
        signed(src.to_string().as_bytes(), true),
    );
    m["github"]["repository_id"] = json!(55);
    m["manifest_seq"] = json!(10);
    m["artifacts"][0]["urls"] = json!(["https://cdn.example.org/asset.exe"]);
    f.listing(55, "other/nx", UPDATE, document(&m));
    assert!(install.run(&f).unwrap().available);
    f.calls.lock().unwrap().clear();
    install.run(&f).unwrap();
    assert!(!f
        .calls
        .lock()
        .unwrap()
        .iter()
        .any(|url| url.contains(&OLD.to_string())));
}
#[test]
fn numeric_fallback_checks_id_and_resolved_name() {
    let install = Install::new();
    let mut f = Fake::default();
    f.listing(OLD, "changed/name", UPDATE, document(&next_manifest()));
    let base = format!("https://api.github.com/repositories/{OLD}");
    let r = f
        .responses
        .remove(&format!("{base}/releases/latest"))
        .unwrap();
    f.responses.insert(
        "https://api.github.com/repos/changed/name/releases/latest".into(),
        r,
    );
    for id in [42, OLD] {
        f.add(
            &base,
            200,
            json!({"id":id,"full_name":"changed/name"})
                .to_string()
                .into_bytes(),
        );
        assert_eq!(install.run(&f).is_ok(), id == OLD);
    }
}
#[test]
fn reliability_clock() {
    let install = Install::new();
    let local = local_build(&install.0).unwrap();
    let at = now();
    State::load(&install.0, &local, at)
        .unwrap()
        .save(&install.0)
        .unwrap();
    assert_eq!(State::load(&install.0, &local, at - 60).unwrap().clock, at);
}
#[test]
fn persisted_replay_and_dual_source_conflicts() {
    let install = Install::new();
    let mut f = Fake::default();
    let mut m = next_manifest();
    f.add(PRIMARY, 200, document(&m));
    install.run(&f).unwrap();
    for seq in [8, 9, 10] {
        let mut bad = m.clone();
        bad["manifest_seq"] = json!(seq);
        if seq == 9 {
            bad["notes"] = json!("other");
        }
        if seq == 10 {
            bad["artifacts"][0]["sha256"] = json!("b".repeat(64));
        }
        f.add(PRIMARY, 200, document(&bad));
        assert!(install.run(&f).is_err());
    }
    f.listing(OLD, "other/repo", UPDATE, document(&m));
    assert!(Install::new().run(&f).is_err());
    m["manifest_seq"] = json!(11);
    m["build_number"] = json!(ReleaseIdentity::local().build_number + 2);
    f.add(PRIMARY, 200, document(&m));
    assert!(install.run(&f).unwrap().available);
}
#[test]
fn rate_limit_and_redirect_policy() {
    let cancel = AtomicBool::new(false);
    let api = "https://api.github.com/repositories/1390625230/releases/latest";
    let policy = OriginPolicy::default();
    for status in [403, 429] {
        let mut f = Fake::default();
        f.add(api, status, vec![]);
        f.responses
            .get_mut(api)
            .unwrap()
            .headers
            .push(("Retry-After".into(), "60".into()));
        let retry = AtomicI64::new(0);
        let route = transport::Route::new(&f, &cancel, &retry, 10);
        for _ in 0..2 {
            assert!(route.metadata(&policy, api, LIMIT).is_err());
        }
        assert_eq!(f.calls.lock().unwrap().len(), 1);
        assert!(retry.load(std::sync::atomic::Ordering::Relaxed) >= now() + 58);
    }
    for ip in [
        "127.0.0.1",
        "169.254.1.2",
        "10.1.2.3",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fc00::1",
    ] {
        assert!(!crate::quota_net::update::public(ip.parse().unwrap()));
    }
    for target in [
        "http://github.com/a",
        "https://github.com:444/a",
        "https://a@github.com/a",
        "https://localhost/a",
        "https://github.com/a#b",
        "https://github.com\\evil/a",
        "https://127.0.0.1/a",
        "https://evil.org/a",
        "https://release-assets.githubusercontent.com/a?token=test",
    ] {
        let mut f = Fake::default();
        f.add(PRIMARY, 302, vec![]);
        f.responses
            .get_mut(PRIMARY)
            .unwrap()
            .headers
            .push(("location".into(), target.into()));
        f.add(target, 200, vec![1]);
        let retry = AtomicI64::new(0);
        let ok = transport::Route::new(&f, &cancel, &retry, 10)
            .metadata(&policy, PRIMARY, LIMIT)
            .is_ok();
        assert_eq!(ok, target.contains("release-assets."));
    }
}

#[test]
fn image_checks_size_hash_machine_and_embedded_identity() {
    let mut image = vec![0; 1024];
    image[..2].copy_from_slice(b"MZ");
    image[60] = 128;
    image[128..134].copy_from_slice(b"PE\0\0\x64\x86");
    let marker: Vec<_> = "nx.desktop.windows/0.1.8/2/9\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    image[256..256 + marker.len()].copy_from_slice(&marker);
    let signed_image = |bytes: &[u8]| {
        let mut m = manifest();
        m["artifacts"][0]["sha256"] = json!(sha256::digest_hex(bytes));
        verify(document(&m)).unwrap()
    };
    let v = signed_image(&image);
    v.verify_pe(&image).unwrap();
    assert!(v.verify_pe(&image[..1023]).is_err());
    image[132] = 0;
    assert!(signed_image(&image).verify_pe(&image).is_err());
    image[132] = 0x64;
    image[256] = 0;
    assert!(signed_image(&image).verify_pe(&image).is_err());
    image[256] = b'n';
    image[1000] = 1;
    assert!(v.verify_pe(&image).is_err());
}
#[test]
fn equal_build_requires_same_bytes_and_equal_sequence_requires_same_payload() {
    let v = verify(document(&manifest())).unwrap();
    let mut state = State {
        clock: now(),
        committed: v.mark.build.clone(),
        latest: Some(v.mark.clone()),
        sources: None,
    };
    assert!(!state.accept(&v).unwrap());
    state.committed.hash = "b".repeat(64);
    assert!(state.accept(&v).is_err());
    let mut keys = trust();
    keys.release.clear();
    assert!(keys.verify(&v.raw, false).is_err());
    keys.threshold = 2;
    let raw = signed(b"{}", true);
    let mut dup: Value = parse(&raw).unwrap();
    dup["signatures"] = json!([dup["signatures"][0], dup["signatures"][0]]);
    assert!(keys.verify(dup.to_string().as_bytes(), true).is_err());
}
