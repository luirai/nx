use super::*;
use crate::ports::HttpResponse;
use std::time::{Duration, Instant};
use url::Url;

#[derive(Clone, Default, Debug)]
pub struct OriginPolicy(Vec<String>);
impl OriginPolicy {
    pub(super) fn new(hosts: Vec<String>) -> Result<Self> {
        require(hosts.len() <= 16)?;
        for host in &hosts {
            require(
                host.contains('.')
                    && host.len() <= 253
                    && host.split('.').all(|part| {
                        !part.is_empty()
                            && part.len() <= 63
                            && !part.starts_with('-')
                            && !part.ends_with('-')
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    }),
            )?;
        }
        Ok(Self(hosts))
    }
    pub fn validate(&self, raw: &str) -> Result<Url> {
        require(
            raw.len() <= 8192
                && raw.is_ascii()
                && !raw
                    .bytes()
                    .any(|b| b <= 32 || matches!(b, 127 | b'\\' | b'#')),
        )?;
        let url = Url::parse(raw).map_err(|_| err("invalid update URL"))?;
        let host = url.domain().ok_or_else(|| err("invalid update host"))?;
        let authority = raw
            .strip_prefix("https://")
            .and_then(|s| s.split_once('/'))
            .map(|(a, _)| a)
            .unwrap_or("");
        require(
            (authority == host || authority == format!("{host}:443"))
                && url.port_or_known_default() == Some(443)
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none(),
        )?;
        require(
            matches!(
                host,
                "nx.lumierex.cn"
                    | "api.github.com"
                    | "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            ) || self.0.iter().any(|h| h == host),
        )?;
        Ok(url)
    }
}
pub trait UpdateTransport: Sync {
    fn get(
        &self,
        policy: &OriginPolicy,
        url: &str,
        limit: usize,
        deadline: Instant,
        cancel: &AtomicBool,
        progress: DownloadProgress<'_>,
        expected: Option<&Image>,
    ) -> Result<HttpResponse>;
}
impl UpdateTransport for super::super::SystemReleaseSource {
    fn get(
        &self,
        policy: &OriginPolicy,
        url: &str,
        limit: usize,
        deadline: Instant,
        cancel: &AtomicBool,
        progress: DownloadProgress<'_>,
        expected: Option<&Image>,
    ) -> Result<HttpResponse> {
        crate::quota_net::update_get(policy, url, limit, deadline, cancel, progress, expected)
    }
}
pub(super) struct Route<'a> {
    pub transport: &'a dyn UpdateTransport,
    pub cancel: &'a AtomicBool,
    pub deadline: Instant,
    pub retry: &'a std::sync::atomic::AtomicI64,
}
impl Route<'_> {
    pub fn fetch(
        &self,
        policy: &OriginPolicy,
        start: &str,
        limit: usize,
        expected: Option<&Image>,
        progress: DownloadProgress<'_>,
    ) -> Result<Vec<u8>> {
        let mut url = start.to_owned();
        for _ in 0..6 {
            check_cancel(self.cancel)?;
            let parsed = policy.validate(&url)?;
            let api = parsed.domain() == Some("api.github.com");
            if api && self.retry.load(std::sync::atomic::Ordering::Relaxed) > now() {
                return Err(err("GitHub rate limited"));
            }
            require(Instant::now() < self.deadline)?;
            let res = self.transport.get(
                policy,
                &url,
                limit,
                self.deadline,
                self.cancel,
                progress,
                expected,
            )?;
            check_cancel(self.cancel)?;
            require(res.body.len() <= limit && Instant::now() <= self.deadline)?;
            let header = |name: &str| {
                let mut values = res
                    .headers
                    .iter()
                    .filter(|(key, _)| key.eq_ignore_ascii_case(name));
                values
                    .next()
                    .filter(|_| values.next().is_none())
                    .map(|(_, v)| v.as_str())
            };
            match res.status {
                200 => return Ok(res.body),
                403 | 429 if api => {
                    let delay = header("retry-after")
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(900)
                        .clamp(1, 86400);
                    self.retry
                        .fetch_max(now() + delay as i64, std::sync::atomic::Ordering::Relaxed);
                    return Err(err("GitHub rate limited"));
                }
                301 | 302 | 303 | 307 | 308 if !api => {
                    url = header("location")
                        .ok_or_else(|| err("invalid update redirect"))?
                        .into();
                    require(policy.validate(&url)?.domain() != Some("api.github.com"))?;
                }
                _ => return Err(err("update request failed")),
            }
        }
        Err(err("too many update redirects"))
    }
    pub fn metadata(&self, policy: &OriginPolicy, url: &str, limit: usize) -> Result<Vec<u8>> {
        self.fetch(policy, url, limit, None, &|_, _| {})
    }
    pub fn new<'a>(
        transport: &'a dyn UpdateTransport,
        cancel: &'a AtomicBool,
        retry: &'a std::sync::atomic::AtomicI64,
        seconds: u64,
    ) -> Route<'a> {
        Route {
            transport,
            cancel,
            retry,
            deadline: Instant::now() + Duration::from_secs(seconds),
        }
    }
}
