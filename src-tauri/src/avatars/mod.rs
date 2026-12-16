//! Avatar fetching and caching: backend-fetched images returned as `data:` URLs.
//!
//! Nothing here logs emails, hashes or URLs.

mod cache;
mod sources;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use base64::Engine;
use parking_lot::Mutex;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::ipc::types::{AvatarMode, AvatarSubject};

pub use sources::{RepoForge, Sources};

/// Most subjects accepted by one `avatars_get` call.
pub const MAX_SUBJECTS: usize = 200;
const MIN_SIZE: u32 = 16;
const MAX_SIZE: u32 = 256;
const MAX_BODY: usize = 256 * 1024;
const MAX_IN_FLIGHT: usize = 6;

/// Outcome of one network fetch.
enum Fetched {
    /// A `data:` URL.
    Image(String),
    /// Definitive absence (4xx or not an acceptable image): cached for a day.
    Miss,
    /// Network error, timeout or 5xx: not cached.
    Failed,
}

#[derive(Clone)]
struct MemEntry {
    value: Option<String>,
    stored: SystemTime,
}

/// In-memory and on-disk avatar cache.
#[derive(Default)]
pub struct AvatarCache {
    mem: Mutex<HashMap<(String, u32), MemEntry>>,
}

impl AvatarCache {
    /// Resolves every subject to a `data:` URL or `None`, same length and order
    /// as `subjects`. `dir` is the on-disk cache directory (`None`: memory only).
    /// `forges` maps a repository id to the forge its `RepoAuthor` subjects
    /// are looked up on.
    #[allow(clippy::too_many_arguments)]
    pub async fn get_many(
        &self,
        http: &reqwest::Client,
        dir: Option<&Path>,
        mode: AvatarMode,
        sources: &Sources,
        forges: &HashMap<String, RepoForge>,
        subjects: &[AvatarSubject],
        size: u32,
    ) -> Vec<Option<String>> {
        if mode == AvatarMode::Off {
            return vec![None; subjects.len()];
        }
        let size = size.clamp(MIN_SIZE, MAX_SIZE);
        let now = SystemTime::now();
        let dir = dir.filter(|d| std::fs::create_dir_all(d).is_ok());

        let chains: Vec<Vec<sources::Candidate>> = subjects
            .iter()
            .map(|s| {
                let forge = match s {
                    AvatarSubject::RepoAuthor { repo, .. } => forges.get(repo),
                    _ => None,
                };
                sources::resolve(sources, mode, s, forge, size)
            })
            .collect();

        let mut out: Vec<Option<String>> = vec![None; subjects.len()];
        let mut pending: Vec<usize> = (0..subjects.len())
            .filter(|&i| !chains[i].is_empty())
            .collect();
        let mut round = 0;
        while !pending.is_empty() {
            // One lookup per distinct key this round; `slot[i]` indexes `keys`.
            let mut keys: Vec<sources::Candidate> = Vec::new();
            let mut index: HashMap<String, usize> = HashMap::new();
            let slots: Vec<(usize, usize)> = pending
                .iter()
                .map(|&i| {
                    let c = &chains[i][round];
                    let k = *index.entry(c.key.clone()).or_insert_with(|| {
                        keys.push(c.clone());
                        keys.len() - 1
                    });
                    (i, k)
                })
                .collect();
            let results = self.resolve_keys(http, dir, mode, &keys, size, now).await;
            round += 1;
            pending = slots
                .into_iter()
                .filter_map(|(i, k)| match &results[k] {
                    Some(url) => {
                        out[i] = Some(url.clone());
                        None
                    }
                    None => (round < chains[i].len()).then_some(i),
                })
                .collect();
        }
        out
    }

    /// Cached or fetched value of each candidate key, in order.
    async fn resolve_keys(
        &self,
        http: &reqwest::Client,
        dir: Option<&Path>,
        mode: AvatarMode,
        keys: &[sources::Candidate],
        size: u32,
        now: SystemTime,
    ) -> Vec<Option<String>> {
        let mut results: Vec<Option<String>> = vec![None; keys.len()];
        let mut to_fetch: Vec<usize> = Vec::new();
        for (i, c) in keys.iter().enumerate() {
            match self.lookup(dir, &c.key, size, now) {
                Some(v) => results[i] = v,
                None => to_fetch.push(i),
            }
        }

        let gate = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
        let mut set = JoinSet::new();
        for i in to_fetch {
            let (http, gate, how) = (http.clone(), gate.clone(), keys[i].fetch.clone());
            set.spawn(async move {
                let _permit = gate.acquire_owned().await.ok();
                (i, fetch_candidate(&http, &how, mode, size).await)
            });
        }
        while let Some(joined) = set.join_next().await {
            let Ok((i, fetched)) = joined else { continue };
            let value = match fetched {
                Fetched::Image(url) => Some(url),
                Fetched::Miss => None,
                Fetched::Failed => continue,
            };
            self.store(dir, &keys[i].key, size, value.clone(), now);
            results[i] = value;
        }
        results
    }

    /// `Some(value)` for a fresh cached answer (`None` inside = cached miss).
    fn lookup(
        &self,
        dir: Option<&Path>,
        key: &str,
        size: u32,
        now: SystemTime,
    ) -> Option<Option<String>> {
        let mem_key = (key.to_string(), size);
        let mem = self.mem.lock().get(&mem_key).cloned();
        if let Some(e) = mem {
            if cache::fresh(e.stored, now, e.value.is_none()) {
                return Some(e.value);
            }
        }
        let found = cache::read_disk(&cache::path(dir?, key, size), now)?;
        self.mem.lock().insert(
            mem_key,
            MemEntry {
                value: found.clone(),
                stored: now,
            },
        );
        Some(found)
    }

    fn store(
        &self,
        dir: Option<&Path>,
        key: &str,
        size: u32,
        value: Option<String>,
        now: SystemTime,
    ) {
        if let Some(dir) = dir {
            cache::write_disk(&cache::path(dir, key, size), value.as_deref());
        }
        self.mem
            .lock()
            .insert((key.to_string(), size), MemEntry { value, stored: now });
    }
}

async fn fetch_candidate(
    http: &reqwest::Client,
    how: &sources::Fetch,
    mode: AvatarMode,
    size: u32,
) -> Fetched {
    let lookup = match how {
        sources::Fetch::Image(url) => return fetch(http, url).await,
        sources::Fetch::Lookup(l) => l,
    };
    let (url, image) = match lookup {
        sources::Lookup::GithubCommits { url, token } => {
            let mut req = http
                .get(url)
                .header(reqwest::header::ACCEPT, "application/vnd.github+json");
            if let Some(t) = token {
                req = req.bearer_auth(t);
            }
            let found = match lookup_json(req).await {
                Ok(v) => v,
                Err(f) => return f,
            };
            let avatar = found
                .get(0)
                .and_then(|c| c.get("author"))
                .and_then(|a| a.get("avatar_url"))
                .and_then(|u| u.as_str())
                .map(|u| sources::sized_github_avatar(u, size));
            (url, avatar)
        }
        sources::Lookup::Gitlab { url } => {
            let found = match lookup_json(http.get(url)).await {
                Ok(v) => v,
                Err(f) => return f,
            };
            let avatar = found
                .get("avatar_url")
                .and_then(|u| u.as_str())
                .map(str::to_string);
            (url, avatar)
        }
    };
    match image {
        Some(img) if sources::image_url_allowed(&img, url, mode) => fetch(http, &img).await,
        _ => Fetched::Miss,
    }
}

/// JSON body of a forge API lookup. Auth, rate-limit and server errors are
/// `Failed` (retried later, not cached); other non-200 answers are `Miss`.
async fn lookup_json(req: reqwest::RequestBuilder) -> Result<serde_json::Value, Fetched> {
    let Ok(resp) = req.send().await else {
        return Err(Fetched::Failed);
    };
    let status = resp.status().as_u16();
    if status >= 500 || matches!(status, 401 | 403 | 404 | 429) {
        return Err(Fetched::Failed);
    }
    if status != 200 || resp.content_length().is_some_and(|l| l > MAX_BODY as u64) {
        return Err(Fetched::Miss);
    }
    let Ok(bytes) = resp.bytes().await else {
        return Err(Fetched::Failed);
    };
    if bytes.len() > MAX_BODY {
        return Err(Fetched::Miss);
    }
    serde_json::from_slice(&bytes).map_err(|_| Fetched::Miss)
}

async fn fetch(http: &reqwest::Client, url: &str) -> Fetched {
    let Ok(mut resp) = http.get(url).send().await else {
        return Fetched::Failed;
    };
    let status = resp.status();
    if status.is_server_error() {
        return Fetched::Failed;
    }
    if status.as_u16() != 200 {
        return Fetched::Miss;
    }
    let Some(content_type) = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
    else {
        return Fetched::Miss;
    };
    let valid_type = content_type.starts_with("image/")
        && content_type
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'+' | b'.' | b'-'));
    if !valid_type || resp.content_length().is_some_and(|l| l > MAX_BODY as u64) {
        return Fetched::Miss;
    }
    let mut body: Vec<u8> = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > MAX_BODY {
                    return Fetched::Miss;
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return Fetched::Failed,
        }
    }
    if body.is_empty() {
        return Fetched::Miss;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&body);
    Fetched::Image(format!("data:{content_type};base64,{b64}"))
}
