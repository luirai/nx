//! Stable Windows x64 protocol. Only the signed path is used by the desktop.
use super::{
    check_cancel, err, read, safe, valid_hex, version, DownloadProgress, Image, Release,
    BINARY_LIMIT, METADATA_LIMIT,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use nx_vault::{atomic, sha256};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    io::Result,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

#[path = "transport.rs"]
mod transport;
pub use transport::{OriginPolicy, UpdateTransport};
#[path = "discovery.rs"]
mod discovery;
pub use discovery::check;
pub(super) use discovery::download;
#[cfg(test)]
#[path = "v2_tests.rs"]
mod tests;

const LIMIT: usize = 256 * 1024;
const OLD: u64 = 1390625230;
const DOMAIN: &[u8] = b"nx.desktop.update.v2\0";
const MAX: u64 = (1 << 53) - 1;
fn require(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(err("invalid or conflicting nx update metadata"))
    }
}
fn positive(value: u64) -> Result<()> {
    require((1..=MAX).contains(&value))
}
fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}
fn decode(s: &str) -> Result<Vec<u8>> {
    B64.decode(s).map_err(|_| err("invalid update encoding"))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReleaseIdentity {
    pub display_version: String,
    pub release_epoch: u64,
    pub build_number: u64,
}
impl ReleaseIdentity {
    pub fn local() -> Self {
        Self {
            display_version: crate::PRODUCT_VERSION.into(),
            release_epoch: env!("NX_RELEASE_EPOCH").parse().unwrap(),
            build_number: env!("NX_BUILD_NUMBER").parse().unwrap(),
        }
    }
    fn validate(&self) -> Result<()> {
        version(&self.display_version)?;
        positive(self.release_epoch)?;
        positive(self.build_number)
    }
    pub fn compare(&self, other: &Self) -> Result<Ordering> {
        self.validate()?;
        other.validate()?;
        Ok((self.release_epoch, self.build_number).cmp(&(other.release_epoch, other.build_number)))
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Build {
    identity: ReleaseIdentity,
    hash: String,
}
impl Build {
    fn compare(&self, old: &Self) -> Result<Ordering> {
        require(valid_hex(&self.hash, 64) && valid_hex(&old.hash, 64))?;
        let order = self.identity.compare(&old.identity)?;
        if order == Ordering::Equal {
            require(self.hash == old.hash && self.identity == old.identity)?;
        }
        Ok(order)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signatures: Vec<Sig>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sig {
    kid: String,
    sig: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trust {
    roots: BTreeMap<String, String>,
    threshold: usize,
    release: BTreeMap<String, String>,
    repository_id: Option<u64>,
}
impl Trust {
    fn embedded() -> Result<Self> {
        let config = option_env!("NX_UPDATE_TRUST")
            .ok_or_else(|| err("nx update public keys not configured"))?;
        parse(config.as_bytes())
    }
    fn verify(&self, raw: &[u8], root: bool) -> Result<Vec<u8>> {
        require(raw.len() <= LIMIT)?;
        let envelope: Envelope = parse(raw)?;
        let payload = decode(&envelope.payload)?;
        let (keys, threshold) = if root {
            (&self.roots, self.threshold)
        } else {
            (&self.release, 1)
        };
        require(
            threshold > 0
                && envelope.signatures.len() >= threshold
                && envelope.signatures.len() <= 8,
        )?;
        let message = [DOMAIN, &payload].concat();
        let mut seen = BTreeSet::new();
        for sig in envelope.signatures {
            let public = keys
                .get(&sig.kid)
                .ok_or_else(|| err("unknown signing key"))?;
            let bytes: [u8; 32] = decode(public)?
                .try_into()
                .map_err(|_| err("invalid update key"))?;
            require(!sig.kid.is_empty() && seen.insert(bytes))?;
            let key = VerifyingKey::from_bytes(&bytes).map_err(|_| err("invalid public key"))?;
            let signature =
                Signature::from_slice(&decode(&sig.sig)?).map_err(|_| err("invalid signature"))?;
            key.verify_strict(&message, &signature)
                .map_err(|_| err("update signature rejected"))?;
        }
        Ok(payload)
    }
}
fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    use nx_vault::json::{parse_unique_keys, Json};
    fn bounds(v: &Json, depth: usize) -> bool {
        depth <= 12
            && match v {
                Json::Array(a) => a.len() <= 128 && a.iter().all(|x| bounds(x, depth + 1)),
                Json::Object(o) => {
                    o.len() <= 128
                        && o.iter()
                            .all(|(k, v)| k.len() <= 256 && bounds(v, depth + 1))
                }
                Json::Str(s) => s.len() <= LIMIT,
                _ => true,
            }
    }
    let value = parse_unique_keys(bytes).map_err(|_| err("invalid or duplicate JSON field"))?;
    require(bounds(&value, 0))?;
    serde_json::from_slice(bytes).map_err(|_| err("invalid update schema"))
}
#[derive(Deserialize)]
struct Header {
    schema: u64,
    product_id: String,
    channel: String,
    issued_at: String,
    expires_at: String,
}
impl Header {
    fn validate(&self, at: i64) -> Result<()> {
        let timestamp = |s: &str| {
            OffsetDateTime::parse(s, &Rfc3339)
                .map(|t| t.unix_timestamp())
                .map_err(|_| err("invalid update timestamp"))
        };
        require(
            self.schema == 2
                && self.product_id == "nx.desktop.windows"
                && self.channel == "stable"
                && timestamp(&self.issued_at)? <= at
                && at < timestamp(&self.expires_at)?,
        )
    }
}
#[derive(Debug, Clone, Deserialize)]
struct Artifact {
    platform: String,
    asset_name: String,
    target_name: String,
    size: usize,
    sha256: String,
    urls: Vec<String>,
}
impl Artifact {
    fn image(&self) -> Image {
        Image {
            size: self.size,
            hash: self.sha256.clone(),
        }
    }
}
#[derive(Deserialize)]
struct Github {
    repository_id: u64,
    tag: String,
}
#[derive(Deserialize)]
struct Manifest {
    #[serde(flatten)]
    header: Header,
    manifest_seq: u64,
    min_updater: u64,
    #[serde(flatten)]
    identity: ReleaseIdentity,
    github: Github,
    artifacts: [Artifact; 1],
    #[serde(default)]
    notes: String,
}
#[derive(Deserialize)]
struct Sources {
    #[serde(flatten)]
    header: Header,
    source_seq: u64,
    repository_id: u64,
    hosts: Vec<String>,
}
fn basename(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap();
    (5..=96).contains(&s.len())
        && lower.ends_with(".exe")
        && component(s)
        && !matches!(stem, "con" | "prn" | "aux" | "nul")
        && !(stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
}
fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('.')
        && !s.ends_with('.')
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Watermark {
    seq: u64,
    digest: String,
    build: Build,
}
impl Watermark {
    fn accepts(&self, next: &Self) -> Result<()> {
        positive(self.seq)?;
        positive(next.seq)?;
        require(valid_hex(&self.digest, 64) && valid_hex(&next.digest, 64))?;
        let order = next.build.compare(&self.build)?;
        require(
            (next.seq > self.seq && order != Ordering::Less)
                || (next.seq == self.seq && next.digest == self.digest && order == Ordering::Equal),
        )
    }
}
#[derive(Clone, Debug)]
pub(super) struct Verified {
    raw: Vec<u8>,
    mark: Watermark,
    artifact: Artifact,
    policy: OriginPolicy,
    repository: u64,
    tag: String,
    notes: String,
}
impl Verified {
    fn verify(raw: Vec<u8>, trust: &Trust, policy: &OriginPolicy, at: i64) -> Result<Self> {
        let bytes = trust.verify(&raw, false)?;
        let m: Manifest = parse(&bytes)?;
        m.header.validate(at)?;
        positive(m.manifest_seq)?;
        positive(m.github.repository_id)?;
        m.identity.validate()?;
        let [a] = m.artifacts;
        require(
            (1..=2).contains(&m.min_updater)
                && component(&m.github.tag)
                && a.platform == "windows-x86_64"
                && basename(&a.asset_name)
                && basename(&a.target_name)
                && a.image().valid()
                && a.urls.len() <= 8
                && m.notes.len() <= 4000,
        )?;
        for url in &a.urls {
            policy.validate(url)?;
        }
        let mark = Watermark {
            seq: m.manifest_seq,
            digest: sha256::digest_hex(&bytes),
            build: Build {
                identity: m.identity,
                hash: a.sha256.clone(),
            },
        };
        Ok(Self {
            raw,
            mark,
            artifact: a,
            policy: policy.clone(),
            repository: m.github.repository_id,
            tag: m.github.tag,
            notes: m.notes,
        })
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        self.mark.build.identity == other.mark.build.identity
            && self.artifact.target_name == other.artifact.target_name
            && self.artifact.image() == other.artifact.image()
    }
    fn verify_pe(&self, bytes: &[u8]) -> Result<()> {
        self.artifact.image().verify(bytes)?;
        let offset = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
        require(bytes.get(offset..offset + 6) == Some(b"PE\0\0\x64\x86"))?;
        let id = &self.mark.build.identity;
        let marker = format!(
            "nx.desktop.windows/{}/{}/{}\0",
            id.display_version, id.release_epoch, id.build_number
        );
        let pattern: Vec<_> = marker.encode_utf16().flat_map(u16::to_le_bytes).collect();
        require(bytes.windows(pattern.len()).any(|w| w == pattern))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    clock: i64,
    committed: Build,
    latest: Option<Watermark>,
    sources: Option<String>,
}
fn state_path(exe: &Path) -> Result<PathBuf> {
    let root = exe
        .parent()
        .ok_or_else(|| err("missing installation root"))?;
    safe(&root.join(".nx-update/stable-windows-x86_64.json"))
}
impl State {
    fn load(exe: &Path, local: &Build, at: i64) -> Result<Self> {
        let path = state_path(exe)?;
        let mut state: State = if path.try_exists()? {
            parse(&read(&path, METADATA_LIMIT)?)?
        } else {
            Self {
                clock: at,
                committed: local.clone(),
                latest: None,
                sources: None,
            }
        };
        require(
            state.clock > 0
                && at >= state.clock
                && local.compare(&state.committed)? != Ordering::Less,
        )?;
        if let Some(mark) = &state.latest {
            mark.accepts(mark)?;
            local.compare(&mark.build)?;
        }
        state.clock = at;
        state.committed = local.clone();
        Ok(state)
    }
    fn save(&self, exe: &Path) -> Result<()> {
        let path = state_path(exe)?;
        atomic::atomic_replace(&path, &serde_json::to_vec(self)?, true)
            .map_err(|e| err(e.to_string()))
    }
    fn accept(&self, v: &Verified) -> Result<bool> {
        if let Some(old) = &self.latest {
            old.accepts(&v.mark)?;
        }
        match v.mark.build.compare(&self.committed)? {
            Ordering::Less => Err(err("update downgrade rejected")),
            Ordering::Equal => Ok(false),
            Ordering::Greater => Ok(true),
        }
    }
    fn sources(&self, trust: &Trust, at: i64) -> Result<(u64, OriginPolicy)> {
        if let Some(s) = &self.sources {
            let src = source(&decode(s)?, trust)?;
            if src.header.validate(at).is_ok() {
                return Ok((src.repository_id, OriginPolicy::new(src.hosts)?));
            }
        }
        Ok((trust.repository_id.unwrap_or(OLD), OriginPolicy::default()))
    }
    fn authorize(&self, bytes: &[u8], trust: &Trust, at: i64) -> Result<Sources> {
        let src = source(bytes, trust)?;
        src.header.validate(at)?;
        if let Some(old) = &self.sources {
            let raw = decode(old)?;
            let previous = source(&raw, trust)?;
            require(
                src.source_seq > previous.source_seq
                    || (src.source_seq == previous.source_seq
                        && trust.verify(bytes, true)? == trust.verify(&raw, true)?),
            )?;
        }
        Ok(src)
    }
}
fn source(raw: &[u8], trust: &Trust) -> Result<Sources> {
    let src: Sources = parse(&trust.verify(raw, true)?)?;
    positive(src.repository_id)?;
    positive(src.source_seq)?;
    OriginPolicy::new(src.hosts.clone())?;
    Ok(src)
}
fn local_build(exe: &Path) -> Result<Build> {
    Ok(Build {
        identity: ReleaseIdentity::local(),
        hash: sha256::digest_hex(&read(exe, BINARY_LIMIT)?),
    })
}
pub(super) fn revalidate(
    exe: &Path,
    raw: &[u8],
    image: &Image,
    target: &str,
    bytes: &[u8],
) -> Result<()> {
    let at = now();
    let trust = Trust::embedded()?;
    let state = State::load(exe, &local_build(exe)?, at)?;
    let (_, policy) = state.sources(&trust, at)?;
    let v = Verified::verify(raw.to_vec(), &trust, &policy, at)?;
    require(
        state
            .latest
            .as_ref()
            .is_some_and(|old| old.digest == v.mark.digest)
            && state.accept(&v)?
            && image == &v.artifact.image()
            && target == v.mark.build.identity.display_version,
    )?;
    // Cross-name installation requires the phase-two transaction. Never overwrite the old name.
    require(exe.file_name().and_then(|n| n.to_str()) == Some(&v.artifact.target_name))?;
    v.verify_pe(bytes)
}
pub(super) fn plan_envelope(release: &Release) -> Result<String> {
    Ok(B64.encode(
        &release
            .verified
            .as_ref()
            .ok_or_else(|| err("unsigned release"))?
            .raw,
    ))
}
pub(super) fn unpack(s: &str) -> Result<Vec<u8>> {
    decode(s)
}
