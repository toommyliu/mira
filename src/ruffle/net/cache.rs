use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lru::LruCache;
use reqwest::header::{self, HeaderMap};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use tokio::task::spawn_blocking;
use tokio::time::Instant;

use super::{HttpBody, HttpRequest, HttpResponse, Method};

#[cfg(test)]
mod tests;

const DAY: Duration = Duration::from_hours(24);
const RETENTION: Duration = Duration::from_hours(31 * 24);
const CAPACITY: u64 = 1024 * 1024 * 1024;
const MEMORY_CAPACITY: usize = 64 * 1024 * 1024;
const MAX_SWF: u64 = 16 * 1024 * 1024;
const MAX_ENTRY: u64 = MAX_SWF + 4096;

pub(super) struct Cache {
    dir: PathBuf,
    capacity: u64,
    disk: Mutex<DiskSpace>,
    memory: Mutex<Memory>,
    active: Mutex<HashMap<PathBuf, Weak<AsyncMutex<()>>>>,
}

#[derive(Default)]
struct DiskSpace {
    owner: Option<fs::File>,
    remaining: u64,
    last_scan: Option<Instant>,
}

impl DiskSpace {
    // Only the process holding the directory lock can rely on its free-space estimate.
    fn claim(&mut self, dir: &Path) -> io::Result<bool> {
        if let Some(owner) = &self.owner {
            let locked = owner.metadata()?;
            let current = dir.metadata()?;
            if (locked.dev(), locked.ino()) == (current.dev(), current.ino()) {
                return Ok(true);
            }
            *self = Self::default();
        }
        let owner = fs::File::open(dir)?;
        match owner.try_lock() {
            Ok(()) => {
                self.owner = Some(owner);
                Ok(true)
            }
            Err(fs::TryLockError::WouldBlock) => Ok(false),
            Err(fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

struct Memory {
    entries: LruCache<PathBuf, (Instant, Entry)>,
    bytes: usize,
    limit: usize,
}

impl Memory {
    fn get(&mut self, path: &Path) -> Option<Entry> {
        let (loaded, entry) = self.entries.get(path)?;
        (loaded.elapsed() < DAY).then(|| entry.clone())
    }

    fn remove(&mut self, path: &Path) {
        if let Some((_, entry)) = self.entries.pop(path) {
            self.bytes -= entry.bytes.capacity();
        }
    }

    fn insert(&mut self, path: PathBuf, entry: Entry) {
        self.remove(&path);
        self.bytes += entry.bytes.capacity();
        self.entries.put(path, (Instant::now(), entry));
        while self.bytes > self.limit {
            let (_, (_, evicted)) = self.entries.pop_lru().unwrap();
            self.bytes -= evicted.bytes.capacity();
        }
    }
}

impl Cache {
    pub fn shared() -> Option<Arc<Self>> {
        static CACHE: LazyLock<Option<Arc<Cache>>> = LazyLock::new(|| {
            Some(Cache::new(
                dirs::cache_dir()?.join("Mira/gamefiles"),
                CAPACITY,
            ))
        });
        CACHE.clone()
    }

    fn new(dir: PathBuf, capacity: u64) -> Arc<Self> {
        Arc::new(Self {
            dir,
            capacity,
            disk: Mutex::default(),
            memory: Mutex::new(Memory {
                entries: LruCache::unbounded(),
                bytes: 0,
                limit: MEMORY_CAPACITY,
            }),
            active: Mutex::default(),
        })
    }

    pub async fn lookup(self: Arc<Self>, request: &HttpRequest) -> Option<(Slot, Option<Entry>)> {
        let url = &request.url;
        if request.method != Method::GET
            || request.body.is_some()
            || !request.headers.is_empty()
            || url.host_str() != Some("game.aq.com")
            || !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || !url.path().starts_with("/game/gamefiles/")
            || !url
                .path()
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("swf"))
        {
            return None;
        }
        // The loader randomizes ?ver on every launch. A new query must still validate the file.
        let key = &url[..url::Position::AfterPath];
        let path = self
            .dir
            .join(hex::encode(Sha256::digest(key)))
            .with_extension("entry");
        let lock = {
            let mut active = self.active.lock().unwrap();
            active.retain(|_, lock| lock.strong_count() > 0);
            let weak = active.entry(path.clone()).or_default();
            weak.upgrade().unwrap_or_else(|| {
                let lock = Arc::new(AsyncMutex::new(()));
                *weak = Arc::downgrade(&lock);
                lock
            })
        };
        // AQW's reloadCurrentMap adds a random number. A retry must not queue behind a stuck download.
        let guard = if url.path().starts_with("/game/gamefiles/maps/")
            && url
                .query_pairs()
                .next()
                .is_some_and(|(key, value)| value.is_empty() && key.parse::<f64>().is_ok())
        {
            lock.try_lock_owned().ok()?
        } else {
            lock.lock_owned().await
        };
        let slot = Slot {
            cache: self,
            path,
            version: Sha256::digest(url.as_str()).into(),
            _guard: guard,
        };
        let hit = slot.cache.memory.lock().unwrap().get(&slot.path);
        if hit.is_some() {
            return Some((slot, hit));
        }
        spawn_blocking(move || {
            let cache = &slot.cache;
            if let Ok(mut disk) = cache.disk.try_lock()
                && disk.last_scan.is_none_or(|last| last.elapsed() >= DAY)
                && disk.claim(&cache.dir).unwrap_or(false)
            {
                disk.remaining = cache.trim(0, None).unwrap_or_default();
                disk.last_scan = Some(Instant::now());
            }
            let entry = Entry::read(&slot.path);
            if let Some(entry) = &entry {
                slot.remember(entry.clone());
            }
            (slot, entry)
        })
        .await
        .ok()
    }

    fn write(&self, path: &Path, entry: &Entry) -> io::Result<()> {
        let meta = serde_json::to_vec(&entry.meta)?;
        let len = (meta.len() + 1 + entry.bytes.len() + 32) as u64;
        if len > MAX_ENTRY || len > self.capacity {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        if !self.disk.lock().unwrap().claim(&self.dir)? {
            return Ok(());
        }
        let mut file = tempfile::Builder::new()
            .suffix(".part")
            .tempfile_in(&self.dir)?;
        file.write_all(&entry.bytes)?;
        file.write_all(b"\n")?;
        file.write_all(&meta)?;
        let checksum = Sha256::new()
            .chain_update(entry.bytes.as_slice())
            .chain_update(b"\n")
            .chain_update(meta)
            .finalize();
        file.write_all(&checksum)?;
        let mut disk = self.disk.lock().unwrap();
        let remaining = if len > disk.remaining {
            let available = self.trim(len, Some(path))?;
            disk.last_scan = Some(Instant::now());
            available
        } else {
            disk.remaining
        };
        file.persist(path)?;
        disk.remaining = remaining - len;
        Ok(())
    }

    fn trim(&self, needed: u64, replacing: Option<&Path>) -> io::Result<u64> {
        let mut files = Vec::new();
        let mut used = 0;
        for item in fs::read_dir(&self.dir)? {
            let path = item?.path();
            if Some(path.as_path()) == replacing {
                continue;
            }
            let temp = match path.extension().and_then(|ext| ext.to_str()) {
                Some("part") => true,
                Some("entry") => false,
                _ => continue,
            };
            let Ok(meta) = path.metadata() else { continue };
            let modified = meta.modified()?;
            let age = modified.elapsed().unwrap_or_default();
            if age >= RETENTION || (temp && age >= DAY) {
                fs::remove_file(path)?;
            } else if !temp {
                used += meta.len();
                files.push((modified, path, meta.len()));
            }
        }
        if used + needed > self.capacity {
            files.sort_unstable();
            let target = self.capacity.saturating_sub(needed.max(self.capacity / 8));
            for (_, path, len) in files {
                if used <= target {
                    break;
                }
                fs::remove_file(path)?;
                used -= len;
            }
        }
        Ok(self.capacity - used)
    }
}

pub(super) struct Slot {
    cache: Arc<Cache>,
    path: PathBuf,
    version: [u8; 32],
    _guard: OwnedMutexGuard<()>,
}

impl Slot {
    pub fn fresh(&self, entry: &Entry) -> bool {
        entry.meta.version == self.version && entry.meta.expires > now()
    }

    fn remember(&self, entry: Entry) {
        self.cache
            .memory
            .lock()
            .unwrap()
            .insert(self.path.clone(), entry);
    }

    pub fn refresh(&self, entry: &Entry, headers: &HeaderMap) -> bool {
        let Some((max_age, expires)) = freshness(headers, Some(entry.meta.max_age)) else {
            return false;
        };
        let mut memory = self.cache.memory.lock().unwrap();
        if let Some((_, cached)) = memory.entries.get_mut(&self.path) {
            cached.meta.version = self.version;
            cached.meta.max_age = max_age;
            cached.meta.expires = expires;
        }
        true
    }

    pub async fn remove(self) {
        self.cache.memory.lock().unwrap().remove(&self.path);
        let _ = spawn_blocking(move || {
            let _guard = self._guard;
            let mut disk = self.cache.disk.lock().unwrap();
            if disk.claim(&self.cache.dir).unwrap_or(false) {
                let _ = fs::remove_file(self.path);
            }
        })
        .await;
    }

    pub async fn save(self, entry: Entry) {
        let _ = spawn_blocking(move || {
            if let Err(error) = self.cache.write(&self.path, &entry) {
                tracing::debug!(%error, "could not cache SWF");
            }
            self.remember(entry);
        })
        .await;
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Metadata {
    version: [u8; 32],
    max_age: u64,
    expires: u64,
    etag: String,
    content_type: String,
}

#[derive(Clone)]
pub(super) struct Entry {
    meta: Metadata,
    pub bytes: Arc<Vec<u8>>,
}

impl Entry {
    fn read(path: &Path) -> Option<Self> {
        let file = fs::File::open(path).ok()?;
        let info = file.metadata().ok()?;
        if info.len() > MAX_ENTRY {
            return None;
        }
        let mut bytes = Vec::with_capacity(info.len() as usize + 1);
        (&file).take(MAX_ENTRY + 1).read_to_end(&mut bytes).ok()?;
        let (data, checksum) = bytes.split_at(bytes.len().checked_sub(32)?);
        let split = data.iter().rposition(|&b| b == b'\n')?;
        if Sha256::digest(data)[..] != *checksum {
            return None;
        }
        let meta: Metadata = serde_json::from_slice(&data[split + 1..]).ok()?;
        header::HeaderValue::from_str(&meta.etag).ok()?;
        if info.modified().ok()?.elapsed().is_ok_and(|age| age >= DAY) {
            let _ = file.set_modified(SystemTime::now());
        }
        bytes.truncate(split);
        Some(Self {
            meta,
            bytes: Arc::new(bytes),
        })
    }

    pub fn etag(&self) -> &str {
        &self.meta.etag
    }

    pub fn into_response(self, url: url::Url) -> HttpResponse {
        let (tx, chunks) = async_channel::bounded(1);
        let length = self.bytes.len() as u64;
        tx.try_send(Arc::unwrap_or_clone(self.bytes)).unwrap();
        HttpResponse {
            url,
            status: 200,
            content_type: Some(self.meta.content_type),
            length: Some(length),
            body: HttpBody {
                chunks,
                failure: Default::default(),
            },
        }
    }

    pub fn start(slot: &Slot, response: &reqwest::Response) -> Option<Self> {
        let length = response.content_length()?;
        let headers = response.headers();
        if response.status() != 200
            || !(1..=MAX_SWF).contains(&length)
            || headers.contains_key(header::CONTENT_RANGE)
            || headers.contains_key(header::CONTENT_ENCODING)
        {
            return None;
        }
        let content_type = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
        if !content_type.eq_ignore_ascii_case("application/x-shockwave-flash") {
            return None;
        }
        let etag = headers.get(header::ETAG)?.to_str().ok()?;
        let tag = etag.strip_prefix("W/").unwrap_or(etag);
        if tag.len() < 2 || !tag.starts_with('"') || !tag.ends_with('"') {
            return None;
        }
        let (max_age, expires) = freshness(headers, None)?;
        Some(Self {
            meta: Metadata {
                version: slot.version,
                max_age,
                expires,
                etag: etag.into(),
                content_type: content_type.into(),
            },
            bytes: Arc::new(Vec::with_capacity(length as usize)),
        })
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn freshness(headers: &HeaderMap, previous: Option<u64>) -> Option<(u64, u64)> {
    for value in headers.get_all(header::VARY) {
        if !value
            .to_str()
            .ok()?
            .trim()
            .eq_ignore_ascii_case("accept-encoding")
        {
            return None;
        }
    }
    let mut public = false;
    let mut max_age = None;
    for value in headers.get_all(header::CACHE_CONTROL) {
        for directive in value.to_str().ok()?.split(',') {
            let directive = directive.trim().to_ascii_lowercase();
            match directive.as_str() {
                "public" => public = true,
                "immutable" | "must-revalidate" => {}
                _ if max_age.is_none() => {
                    max_age = Some(directive.strip_prefix("max-age=")?.parse::<u64>().ok()?)
                }
                _ => return None,
            }
        }
    }
    let max_age = if !headers.contains_key(header::CACHE_CONTROL) {
        previous?
    } else if public {
        max_age?
    } else {
        return None;
    };
    let now = now();
    let mut age = 0;
    if let Some(value) = headers.get(header::AGE) {
        age = value.to_str().ok()?.parse().ok()?;
    }
    if let Some(value) = headers.get(header::DATE) {
        let date = httpdate::parse_http_date(value.to_str().ok()?).ok()?;
        age = age.max(now.saturating_sub(date.duration_since(UNIX_EPOCH).ok()?.as_secs()));
    }
    Some((max_age, now.saturating_add(max_age.saturating_sub(age))))
}
