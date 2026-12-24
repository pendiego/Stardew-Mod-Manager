//! Blocking HTTP on one shared agent.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::OnceLock,
    time::Duration,
};

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use ureq::Agent;

use crate::{Error, Result};

pub const USER_AGENT: &str = concat!("StardewModManager/", env!("CARGO_PKG_VERSION"));
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY: u64 = 64 << 20;

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .user_agent(USER_AGENT)
            .timeout_connect(Some(TIMEOUT))
            .timeout_recv_response(Some(TIMEOUT))
            .build()
            .into()
    })
}

fn error(e: ureq::Error) -> Error {
    match e {
        ureq::Error::StatusCode(code) => Error::new("http", code.to_string()),
        e => Error::new("network", e.to_string()),
    }
}

fn read_all(mut response: ureq::http::Response<ureq::Body>, limit: u64) -> Result<Vec<u8>> {
    response.body_mut().with_config().limit(limit).read_to_vec().map_err(error)
}

pub fn get_bytes(url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
    get_limited(url, headers, MAX_BODY)
}

/// Fails when the body is larger than `limit`.
pub fn get_limited(url: &str, headers: &[(&str, &str)], limit: u64) -> Result<Vec<u8>> {
    let mut request = agent().get(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    read_all(request.config().timeout_recv_body(Some(TIMEOUT)).build().call().map_err(error)?, limit)
}

pub fn get_json<T: DeserializeOwned>(url: &str, headers: &[(&str, &str)]) -> Result<T> {
    serde_json::from_slice(&get_bytes(url, headers)?).map_err(|e| Error::new("http", e.to_string()))
}

pub fn post_json<T: DeserializeOwned>(url: &str, body: &impl Serialize, headers: &[(&str, &str)]) -> Result<T> {
    let mut request = agent().post(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.config().timeout_recv_body(Some(TIMEOUT)).build().send_json(body).map_err(error)?;
    serde_json::from_slice(&read_all(response, MAX_BODY)?).map_err(|e| Error::new("http", e.to_string()))
}

/// Bytes `start..=end` and the total size of the file. Fails unless the server answers 206.
pub fn range(url: &str, start: u64, end: u64) -> Result<(Vec<u8>, u64)> {
    let response = agent()
        .get(url)
        .header("Range", format!("bytes={start}-{end}"))
        .config()
        .timeout_recv_body(Some(TIMEOUT))
        .build()
        .call()
        .map_err(error)?;
    if response.status() != 206 {
        return Err(Error::new("http", format!("no range support ({})", response.status())));
    }
    let total = response
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit('/').next())
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::new("http", "missing Content-Range"))?;
    Ok((read_all(response, MAX_BODY)?, total))
}

/// Downloads into `<dest>.part`, resumes up to 3 times, verifies size and SHA-256 (hex), then renames.
/// `size` 0 means unknown.
pub fn download(url: &str, dest: &Path, size: u64, sha256: Option<&str>, progress: &dyn Fn(u64, u64)) -> Result<()> {
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = Path::new(&part);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let _ = fs::remove_file(part);
    let mut attempts = 0;
    loop {
        let done = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        match fetch(url, part, done, size, progress) {
            Ok(()) if size == 0 || fs::metadata(part)?.len() >= size => break,
            result => {
                attempts += 1;
                if attempts > 3 {
                    let _ = fs::remove_file(part);
                    return Err(result.err().unwrap_or_else(|| Error::new("network", "download ended early")));
                }
            }
        }
    }
    if let Err(e) = verify(part, size, sha256) {
        let _ = fs::remove_file(part);
        return Err(e);
    }
    fs::rename(part, dest)?;
    Ok(())
}

fn fetch(url: &str, part: &Path, done: u64, size: u64, progress: &dyn Fn(u64, u64)) -> Result<()> {
    let mut request = agent().get(url);
    if done > 0 {
        request = request.header("Range", format!("bytes={done}-"));
    }
    // ureq has no idle timeout, only a whole-body one.
    // shortcut: a stalled download fails after 15 min; read in ranged chunks if that bites.
    let mut response =
        request.config().timeout_recv_body(Some(Duration::from_secs(900))).build().call().map_err(error)?;
    let resumed = done > 0 && response.status() == 206;
    let mut file = if resumed { OpenOptions::new().append(true).open(part)? } else { File::create(part)? };
    let mut total_done = if resumed { done } else { 0 };
    let mut reader = response.body_mut().as_reader();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer).map_err(|e| Error::new("network", e.to_string()))?;
        if n == 0 {
            return Ok(());
        }
        file.write_all(&buffer[..n])?;
        total_done += n as u64;
        progress(total_done, size);
    }
}

fn verify(file: &Path, size: u64, sha256: Option<&str>) -> Result<()> {
    let actual = fs::metadata(file)?.len();
    if size > 0 && actual != size {
        return Err(Error::new("checksum", format!("size {actual}, expected {size}")));
    }
    if let Some(expected) = sha256 {
        let mut hasher = Sha256::new();
        let mut reader = File::open(file)?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
        }
        let hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !hex.eq_ignore_ascii_case(expected) {
            return Err(Error::new("checksum", "SHA-256 mismatch"));
        }
    }
    Ok(())
}
