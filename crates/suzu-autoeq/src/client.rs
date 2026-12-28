//! Downloads, and the cache that makes them work offline.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::index::{Index, Measurement, encode, parse};

const HOST: &str = "https://raw.githubusercontent.com";
const RESULTS: &str = "jaakkopasanen/AutoEq/master/results";
const INDEX_LIMIT: u64 = 5 * 1024 * 1024;
const PRESET_LIMIT: u64 = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// No answer: no network, or the server could not be reached in time.
    Offline,
    /// AutoEq no longer has this.
    Missing,
    /// It answered with something that is no use.
    Bad(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offline => f.write_str("Can't reach AutoEq"),
            Self::Missing => f.write_str("AutoEq no longer has this preset. Try Refresh"),
            Self::Bad(what) => write!(f, "AutoEq sent something unexpected: {what}"),
        }
    }
}

impl std::error::Error for Error {}

/// An index, and why it may be out of date.
#[derive(Debug)]
pub struct Fetched {
    pub index: Index,
    /// Checking for a newer one failed, so this is the saved copy.
    pub stale: Option<Error>,
}

/// Blocks while it works, so keep it off the window's thread.
#[derive(Clone)]
pub struct Client {
    agent: Agent,
    host: String,
    cache: PathBuf,
}

impl Client {
    /// `cache` can be deleted at any time.
    pub fn new(cache: PathBuf) -> Self {
        Self::with_host(cache, HOST, true)
    }

    /// For tests, which bring their own server. The app uses [`Client::new`].
    pub fn with_host(cache: PathBuf, host: &str, https_only: bool) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = Agent::config_builder()
            .https_only(https_only)
            // Never follow a redirect to another host.
            .max_redirects(0)
            .timeout_global(Some(TIMEOUT))
            .tls_config(tls)
            .user_agent("suzu-eq")
            .build();
        Self {
            agent: config.new_agent(),
            host: host.to_owned(),
            cache,
        }
    }

    /// The list of measurements. Goes online the first time, once a day, and
    /// when `refresh` is set. Otherwise it is the saved copy.
    pub fn index(&self, refresh: bool) -> Result<Fetched, Error> {
        let (file, tag_file) = (self.cache.join("INDEX.md"), self.cache.join("etag"));
        let saved = read(&file, INDEX_LIMIT).filter(|text| !parse(text).models.is_empty());
        let tag = saved.as_ref().and_then(|_| read(&tag_file, 1024));
        // The tag is written on every check, so its age is the time since then.
        let fresh = tag.is_some() && age(&tag_file).is_some_and(|age| age < DAY);
        if let (Some(text), true, false) = (&saved, fresh, refresh) {
            return Ok(Fetched {
                index: parse(text),
                stale: None,
            });
        }
        let tag = tag.filter(|tag| !tag.is_empty());
        match (self.get("INDEX.md", INDEX_LIMIT, tag.as_deref()), saved) {
            (Ok(Answer::Same), Some(text)) => {
                let _ = write(&tag_file, tag.as_deref().unwrap_or_default());
                Ok(Fetched {
                    index: parse(&text),
                    stale: None,
                })
            }
            (Ok(Answer::New(text, tag)), saved) => {
                let index = parse(&text);
                if index.models.is_empty() {
                    let error = Error::Bad("an empty list".into());
                    let index = parse(&saved.ok_or_else(|| error.clone())?);
                    return Ok(Fetched {
                        index,
                        stale: Some(error),
                    });
                }
                // Without a cache it still works, only not offline. The old tag
                // goes first: it must never describe a newer list.
                let _ = fs::remove_file(&tag_file);
                if write(&file, &text).is_ok() {
                    let _ = write(&tag_file, &tag);
                }
                Ok(Fetched { index, stale: None })
            }
            (Err(error), Some(text)) => Ok(Fetched {
                index: parse(&text),
                stale: Some(error),
            }),
            (Err(error), None) => Err(error),
            (Ok(Answer::Same), None) => Err(Error::Bad("no list".into())),
        }
    }

    /// The preset's text, from the cache if it was opened before.
    pub fn preset(&self, measurement: &Measurement) -> Result<String, Error> {
        let mut parts: Vec<String> = measurement.path.iter().map(|p| encode(p)).collect();
        // Windows does not allow every name AutoEq uses. Encoded ones it does.
        let file = self
            .cache
            .join("presets")
            .join(format!("{}.txt", file_key(&parts)));
        if let Some(text) = read(&file, PRESET_LIMIT) {
            return Ok(text);
        }
        let name = measurement.path.last().map_or("", String::as_str);
        parts.push(encode(&format!("{name} ParametricEQ.txt")));
        match self.get(&parts.join("/"), PRESET_LIMIT, None)? {
            Answer::New(text, _) => {
                let _ = write(&file, &text);
                Ok(text)
            }
            Answer::Same => Err(Error::Bad("no preset".into())),
        }
    }

    fn get(&self, path: &str, limit: u64, tag: Option<&str>) -> Result<Answer, Error> {
        let mut request = self.agent.get(format!("{}/{RESULTS}/{path}", self.host));
        if let Some(tag) = tag {
            request = request.header("If-None-Match", tag);
        }
        let mut response = request.call().map_err(from_ureq)?;
        match response.status().as_u16() {
            200 => {}
            304 => return Ok(Answer::Same),
            status => return Err(Error::Bad(format!("status {status}"))),
        }
        let tag = response.headers().get("etag");
        let tag = tag.and_then(|t| t.to_str().ok()).unwrap_or("").to_owned();
        let body = response.body_mut().with_config().limit(limit);
        Ok(Answer::New(body.read_to_string().map_err(from_ureq)?, tag))
    }
}

enum Answer {
    New(String, String),
    Same,
}

fn from_ureq(error: ureq::Error) -> Error {
    match error {
        ureq::Error::StatusCode(404) => Error::Missing,
        ureq::Error::StatusCode(status) => Error::Bad(format!("status {status}")),
        ureq::Error::BodyExceedsLimit(_) => Error::Bad("too much data".into()),
        ureq::Error::Io(e) if e.kind() == io::ErrorKind::InvalidData => {
            Error::Bad("not text".into())
        }
        ureq::Error::Io(_)
        | ureq::Error::Timeout(_)
        | ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed => Error::Offline,
        other => Error::Bad(other.to_string()),
    }
}

/// A short, unique and safe file name.
fn file_key(parts: &[String]) -> String {
    // FNV-1a. Two paths would need the same hash and the same name to collide.
    let hash = parts
        .join("/")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let name = parts.last().map_or("", String::as_str);
    let name: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(60)
        .collect();
    format!("{name}-{hash:016x}")
}

fn read(path: &Path, limit: u64) -> Option<String> {
    let size = fs::metadata(path).ok()?.len();
    (size <= limit).then(|| fs::read_to_string(path).ok())?
}

fn age(path: &Path) -> Option<Duration> {
    let written = fs::metadata(path).ok()?.modified().ok()?;
    // A time in the future counts as old.
    SystemTime::now().duration_since(written).ok()
}

/// Never leaves half a file under the real name.
fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests;
