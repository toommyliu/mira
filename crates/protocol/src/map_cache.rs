use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use lru::LruCache;
use reqwest::Client;
use tokio::sync::watch;
use url::Url;

use crate::auth::{AuthError, fetch_swf};
use crate::swf_scan::{MapFile, scan_map, valid_map_filename};

const CAPACITY: usize = 64;
pub type MapResult = Result<Arc<MapFile>, Arc<AuthError>>;

#[derive(Clone)]
pub struct MapCache(Arc<Cache>);

struct Cache {
    http: Client,
    base_url: Url,
    entries: Mutex<Entries>,
}

struct Entries {
    ready: LruCache<String, Arc<MapFile>>,
    loading: HashMap<String, watch::Receiver<Option<MapResult>>>,
}

impl MapCache {
    pub fn new(http: Client, base_url: Url) -> Self {
        Self(Arc::new(Cache {
            http,
            base_url,
            entries: Mutex::new(Entries {
                ready: LruCache::new(NonZeroUsize::new(CAPACITY).unwrap()),
                loading: HashMap::new(),
            }),
        }))
    }

    pub(crate) fn http(&self) -> &Client {
        &self.0.http
    }

    pub(crate) fn base_url(&self) -> &Url {
        &self.0.base_url
    }

    pub async fn get(&self, filename: &str) -> MapResult {
        if !valid_map_filename(filename) {
            return Err(AuthError::Invalid("invalid map filename").into());
        }
        let mut pending = {
            let mut entries = self.0.entries.lock().unwrap();
            if let Some(map) = entries.ready.get(filename) {
                return Ok(map.clone());
            }
            if let Some(rx) = entries
                .loading
                .get(filename)
                .filter(|rx| rx.has_changed().is_ok())
            {
                rx.clone()
            } else {
                if entries.loading.len() >= CAPACITY {
                    return Err(AuthError::Invalid("too many pending maps").into());
                }
                let url = self
                    .0
                    .base_url
                    .join(&format!("gamefiles/maps/{filename}"))
                    .map_err(AuthError::Url)?;
                let cache = self.0.clone();
                let key = filename.to_owned();
                let (tx, rx) = watch::channel(None);
                entries.loading.insert(key.clone(), rx.clone());
                tokio::spawn(async move {
                    let result = fetch_swf(&cache.http, url, scan_map)
                        .await
                        .map(Arc::new)
                        .map_err(Arc::new);
                    let mut entries = cache.entries.lock().unwrap();
                    entries.loading.remove(&key);
                    if let Ok(map) = &result {
                        entries.ready.put(key, map.clone());
                    }
                    tx.send_replace(Some(result));
                });
                rx
            }
        };
        pending
            .changed()
            .await
            .map_err(|_| AuthError::Invalid("map download cancelled"))?;
        pending.borrow().as_ref().unwrap().clone()
    }
}
