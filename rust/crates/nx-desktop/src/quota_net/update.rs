//! Isolated from the credential-bearing WinHTTP pool and system proxy. A fresh
//! transfer pins a validated DNS answer, with normal hostname/TLS verification.
use crate::ports::HttpResponse;
use crate::updater::{v2::OriginPolicy, DownloadProgress, Image};
use curl::easy::{Easy, List};
use sha2::{Digest, Sha256};
use std::{
    io::{Error, Result},
    net::{IpAddr, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};

pub(crate) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            !v.is_private()
                && !v.is_loopback()
                && !v.is_link_local()
                && !v.is_documentation()
                && a != 0
                && a < 224
                && !(a == 100 && (64..128).contains(&b))
                && !(a == 198 && matches!(b, 18 | 19))
                && !(a == 192 && ((b == 0 && c == 0) || (b == 88 && c == 99)))
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            (0x2000..0x4000).contains(&a)
                && a != 0x2002
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                && (a & 0xfff0) != 0x3ff0
        }
    }
}
pub(crate) fn update_get(
    policy: &OriginPolicy,
    raw: &str,
    limit: usize,
    deadline: Instant,
    cancel: &AtomicBool,
    progress: DownloadProgress<'_>,
    expected: Option<&Image>,
) -> Result<HttpResponse> {
    let url = policy.validate(raw)?;
    let host = url.domain().unwrap().to_owned();
    let (tx, rx) = mpsc::channel();
    let name = host.clone();
    std::thread::Builder::new()
        .name("nx-update-dns".into())
        .spawn(move || {
            let result = (name.as_str(), 443)
                .to_socket_addrs()
                .map(|mut list| list.find(|a| public(a.ip())));
            let _ = tx.send(result);
        })?;
    let address = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| Error::other("update DNS timeout"))??
        .ok_or_else(|| Error::other("no public update address"))?;
    let ip = match address.ip() {
        IpAddr::V4(v) => v.to_string(),
        IpAddr::V6(v) => format!("[{v}]"),
    };
    let mut pins = List::new();
    pins.append(&format!("{host}:443:{ip}"))?;
    let mut easy = Easy::new();
    easy.url(url.as_str())?;
    easy.resolve(pins)?;
    easy.proxy("")?;
    easy.follow_location(false)?;
    easy.useragent("nx-desktop-updater/2")?;
    easy.progress(true)?;
    easy.max_filesize(limit as u64)?;
    let budget = deadline.saturating_duration_since(Instant::now());
    if budget.as_millis() == 0 || cancel.load(Ordering::Acquire) {
        return Err(Error::other("update cancelled or timed out"));
    }
    easy.timeout(budget)?;
    let mut body = Vec::new();
    let mut headers = Vec::new();
    let mut digest = Sha256::new();
    {
        let mut transfer = easy.transfer();
        transfer.progress_function(|_, _, _, _| {
            !cancel.load(Ordering::Acquire) && Instant::now() < deadline
        })?;
        transfer.header_function(|line| {
            if line.starts_with(b"HTTP/") {
                headers.clear()
            }
            if let Ok(s) = std::str::from_utf8(line) {
                if let Some((key, value)) = s.split_once(':') {
                    if key.eq_ignore_ascii_case("location")
                        || key.eq_ignore_ascii_case("retry-after")
                    {
                        if headers.len() >= 8 || value.len() > 8192 {
                            return false;
                        }
                        headers.push((key.to_string(), value.trim().to_string()));
                    }
                }
            }
            true
        })?;
        transfer.write_function(|chunk| {
            if chunk.len() > limit - body.len() || cancel.load(Ordering::Acquire) {
                return Ok(0);
            }
            if let Some(image) = expected {
                digest.update(chunk);
                progress(body.len() + chunk.len(), Some(image.size));
            }
            body.extend_from_slice(chunk);
            Ok(chunk.len())
        })?;
        transfer
            .perform()
            .map_err(|_| Error::other("update transfer failed"))?;
    }
    let status = easy.response_code()? as u16;
    if let Some(image) = expected.filter(|_| status == 200) {
        if body.len() != image.size || nx_vault::sha256::hex(&digest.finalize()) != image.hash {
            return Err(Error::other("update image mismatch"));
        }
    }
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}
