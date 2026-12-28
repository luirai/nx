use super::transport::Route;
use super::*;
use std::{
    sync::{atomic::AtomicI64, mpsc},
    time::Duration,
};
const PRIMARY: &str = "https://nx.lumierex.cn/releases/latest.json";
const UPDATE: &str = "nx-update-v2.json";
const SOURCE: &str = "nx-discovery-v2.json";
static RETRY: AtomicI64 = AtomicI64::new(0);
#[derive(Deserialize)]
struct Repo {
    id: u64,
    full_name: String,
}
#[derive(Deserialize)]
struct Listing {
    url: String,
    id: u64,
    repository_id: Option<u64>,
    draft: bool,
    prerelease: bool,
    tag_name: String,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    browser_download_url: String,
    size: usize,
    digest: Option<String>,
}
fn repo_name(s: &str) -> Result<&str> {
    let (owner, name) = s.split_once('/').ok_or_else(|| err("invalid repository"))?;
    require(component(owner) && component(name))?;
    Ok(s)
}
impl Listing {
    fn name(&self) -> Result<&str> {
        positive(self.id)?;
        repo_name(
            self.url
                .strip_prefix("https://api.github.com/repos/")
                .and_then(|s| s.strip_suffix(&format!("/releases/{}", self.id)))
                .ok_or_else(|| err("invalid release URL"))?,
        )
    }
    fn asset(&self, name: &str) -> Result<&Asset> {
        let mut found = self.assets.iter().filter(|a| a.name == name);
        let item = found.next().ok_or_else(|| err("missing release asset"))?;
        require(
            found.next().is_none()
                && item.state == "uploaded"
                && item.browser_download_url
                    == format!(
                        "https://github.com/{}/releases/download/{}/{name}",
                        self.name()?,
                        self.tag_name
                    ),
        )?;
        Ok(item)
    }
    fn binary(&self, v: &Verified) -> Result<String> {
        require(self.tag_name == v.tag)?;
        let item = self.asset(&v.artifact.asset_name)?;
        require(
            item.size == v.artifact.size
                && item.digest.as_deref() == Some(&format!("sha256:{}", v.artifact.sha256)),
        )?;
        Ok(item.browser_download_url.clone())
    }
}
impl Route<'_> {
    fn latest(&self, id: u64) -> Result<Listing> {
        positive(id)?;
        let base = format!("https://api.github.com/repositories/{id}");
        let api = |url: &str| self.metadata(&OriginPolicy::default(), url, METADATA_LIMIT);
        let list = |url: &str, expected: Option<&str>| -> Result<Listing> {
            let r: Listing = parse(&api(url)?)?;
            let name = r.name()?;
            require(
                !r.draft
                    && !r.prerelease
                    && component(&r.tag_name)
                    && r.repository_id.is_none_or(|rid| rid == id)
                    && expected.is_none_or(|s| s == name),
            )?;
            Ok(r)
        };
        if let Ok(bytes) = api(&format!("{base}/releases/latest")) {
            let r: Listing = parse(&bytes)?;
            r.name()?;
            require(
                !r.draft
                    && !r.prerelease
                    && component(&r.tag_name)
                    && r.repository_id.is_none_or(|rid| rid == id),
            )?;
            return Ok(r);
        }
        let resolve = || -> Result<String> {
            let repo: Repo = parse(&api(&base)?)?;
            require(repo.id == id)?;
            repo_name(&repo.full_name)?;
            Ok(repo.full_name)
        };
        for _ in 0..2 {
            let name = resolve()?;
            if let Ok(r) = list(
                &format!("https://api.github.com/repos/{name}/releases/latest"),
                Some(&name),
            ) {
                if resolve()? == name {
                    return Ok(r);
                }
            }
        }
        Err(err("repository identity changed"))
    }
    fn document(&self, r: &Listing, name: &str, policy: &OriginPolicy) -> Result<Vec<u8>> {
        let a = r.asset(name)?;
        require((1..=LIMIT).contains(&a.size))?;
        let body = self.metadata(policy, &a.browser_download_url, LIMIT)?;
        require(body.len() == a.size)?;
        Ok(body)
    }
    fn backup(
        &self,
        state: &State,
        trust: &Trust,
        at: i64,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>, u64, String)> {
        let (id, policy) = state.sources(trust, at)?;
        let (mut repo, mut listing) = match self.latest(id) {
            Ok(r) => (id, r),
            Err(_) if id != OLD => (OLD, self.latest(OLD)?),
            Err(e) => return Err(e),
        };
        let mut config = None;
        let mut active = policy;
        if listing.assets.iter().any(|a| a.name == SOURCE) {
            let bytes = self.document(&listing, SOURCE, &active)?;
            let src = state.authorize(&bytes, trust, at)?;
            active = OriginPolicy::new(src.hosts)?;
            if src.repository_id != repo {
                repo = src.repository_id;
                listing = self.latest(repo)?;
            }
            config = Some(bytes);
        }
        Ok((
            self.document(&listing, UPDATE, &active)?,
            config,
            repo,
            listing.tag_name,
        ))
    }
}
fn choose(a: Option<Verified>, b: Option<Verified>) -> Result<Verified> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let (lo, hi) = if a.mark.seq < b.mark.seq {
                (a, b)
            } else {
                (b, a)
            };
            lo.mark.accepts(&hi.mark)?;
            Ok(hi)
        }
        (Some(v), None) | (None, Some(v)) => Ok(v),
        _ => Err(err("暂时无法验证更新")),
    }
}
pub fn check(transport: &dyn UpdateTransport, exe: &Path, cancel: &AtomicBool) -> Result<Release> {
    run(transport, exe, cancel, &Trust::embedded()?, &RETRY)
}
pub(super) fn run(
    transport: &dyn UpdateTransport,
    exe: &Path,
    cancel: &AtomicBool,
    trust: &Trust,
    retry: &AtomicI64,
) -> Result<Release> {
    let local = local_build(exe)?;
    let initial = State::load(exe, &local, now())?;
    let (_, policy) = initial.sources(trust, now())?;
    let (primary, backup) = std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        scope.spawn(move || {
            let _ =
                tx.send(Route::new(transport, cancel, retry, 10).metadata(&policy, PRIMARY, LIMIT));
        });
        // Cross-check even on fast success. Slow origins overlap after three seconds.
        let first = rx.recv_timeout(Duration::from_secs(3)).ok();
        let backup = Route::new(transport, cancel, retry, 10).backup(&initial, trust, now());
        (
            first.or_else(|| rx.recv().ok()).and_then(Result::ok),
            backup.ok(),
        )
    });
    check_cancel(cancel)?;
    let _guard = super::super::lock(exe.parent().unwrap())?;
    let at = now();
    let mut state = State::load(exe, &local, at)?;
    if let Some((_, Some(raw), _, _)) = &backup {
        state.authorize(raw, trust, at)?;
        state.sources = Some(B64.encode(raw));
    }
    let (_, policy) = state.sources(trust, at)?;
    let verify = |raw| Verified::verify(raw, trust, &policy, at).ok();
    let a = primary.and_then(verify);
    let b = backup
        .and_then(|(raw, _, id, tag)| verify(raw).filter(|v| v.repository == id && v.tag == tag));
    let v = choose(a, b)?;
    let available = state.accept(&v)?
        && !super::super::transaction::blocked(exe.parent().unwrap(), &v.artifact.sha256)?;
    state.latest = Some(v.mark.clone());
    state.save(exe)?;
    Ok(Release {
        version: v.mark.build.identity.display_version.clone(),
        available,
        notes: v.notes.clone(),
        image: v.artifact.image(),
        url: String::new(),
        verified: Some(v),
    })
}
pub(crate) fn download(
    transport: &dyn UpdateTransport,
    v: &Verified,
    cancel: &AtomicBool,
    progress: DownloadProgress<'_>,
) -> Result<Vec<u8>> {
    let route = Route::new(transport, cancel, &RETRY, 180);
    let image = v.artifact.image();
    let fetch = |url: &str| -> Result<Vec<u8>> {
        let bytes = route.fetch(&v.policy, url, image.size, Some(&image), progress)?;
        v.verify_pe(&bytes)?;
        Ok(bytes)
    };
    for url in &v.artifact.urls {
        if let Ok(bytes) = fetch(url) {
            return Ok(bytes);
        }
    }
    let github = Route::new(transport, cancel, &RETRY, 10)
        .latest(v.repository)?
        .binary(v)?;
    fetch(&github)
}
