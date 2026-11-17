//! Port of `backend/src/osrs/http.ts`: a shared GET-JSON helper, a tiny TTL cache, and the time
//! constants other osrs modules build their own cache lifetimes from.

use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use tokio::sync::Mutex as AsyncMutex;

pub const MINUTE: Duration = Duration::from_secs(60);
pub const HOUR: Duration = Duration::from_secs(60 * 60);

/// Mirrors the TS `NotFoundError` class: a GET that 404'd. Callers that treat "not found" as a
/// normal empty result (e.g. `fetchHiscores`) match on this variant instead of propagating it.
#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("HTTP {status} from {host}")]
    Http { status: u16, host: String },
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Reqwest(#[from] reqwest::Error),
}

/// `getJson<T>(url)`: GETs `url` with the configured User-Agent, 404 becomes [`HttpError::NotFound`],
/// any other non-2xx becomes [`HttpError::Http`] naming the host, like `new Error("HTTP ${status} from ${host}")`.
pub async fn get_json<T: DeserializeOwned>(
    client: &reqwest::Client,
    user_agent: &str,
    url: &str,
) -> Result<T, HttpError> {
    let res = client
        .get(url)
        .header("User-Agent", user_agent)
        .send()
        .await?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(HttpError::NotFound(format!("Not found: {url}")));
    }
    if !res.status().is_success() {
        let host = reqwest::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        return Err(HttpError::Http {
            status: res.status().as_u16(),
            host,
        });
    }
    Ok(res.json::<T>().await?)
}

/// Tiny in-memory TTL cache; enough for a single-user self-hosted app, like the TS `cached()`.
///
/// Unlike the TS version (which keys on `JSON.stringify(args)` and stores the in-flight
/// `Promise` itself, so concurrent callers with the same key share one request), this serializes
/// per-key fetches with an inner async lock: a second caller for the same key waits for the first
/// fetch rather than firing its own, which gives the same "only one request in flight per key"
/// behaviour without needing the value type to be a clonable/shareable future. A failed fetch is
/// never stored, matching `value.catch(() => store.delete(key))`.
type Slot<V> = Arc<AsyncMutex<Option<(Instant, V)>>>;

pub struct TtlCache<K, V> {
    ttl: Duration,
    entries: AsyncMutex<HashMap<K, Slot<V>>>,
}

impl<K, V> TtlCache<K, V>
where
    K: Eq + Hash + Clone,
    V: Clone,
{
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: AsyncMutex::new(HashMap::new()),
        }
    }

    /// Returns the cached value for `key` if it's younger than the TTL, otherwise calls `fetch`
    /// and caches the result (only on success).
    pub async fn get_or_try_init<F, Fut, E>(&self, key: K, fetch: F) -> Result<V, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<V, E>>,
    {
        let slot = {
            let mut entries = self.entries.lock().await;
            entries
                .entry(key)
                .or_insert_with(|| Arc::new(AsyncMutex::new(None)))
                .clone()
        };
        let mut guard = slot.lock().await;
        if let Some((at, value)) = &*guard
            && at.elapsed() < self.ttl
        {
            return Ok(value.clone());
        }
        let value = fetch().await?;
        *guard = Some((Instant::now(), value.clone()));
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn caches_successful_value_until_ttl_elapses() {
        let cache: TtlCache<String, i32> = TtlCache::new(Duration::from_millis(50));
        let calls = Arc::new(AtomicUsize::new(0));

        let fetch = {
            let calls = calls.clone();
            move || {
                let calls = calls.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok::<i32, &'static str>(42)
                }
            }
        };
        let v1 = cache
            .get_or_try_init("k".to_string(), fetch.clone())
            .await
            .unwrap();
        let v2 = cache
            .get_or_try_init("k".to_string(), fetch.clone())
            .await
            .unwrap();
        assert_eq!(v1, 42);
        assert_eq!(v2, 42);
        assert_eq!(calls.load(Ordering::SeqCst), 1, "second call hit the cache");

        tokio::time::sleep(Duration::from_millis(60)).await;
        cache.get_or_try_init("k".to_string(), fetch).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2, "ttl expired, refetched");
    }

    #[tokio::test]
    async fn does_not_cache_failures() {
        let cache: TtlCache<String, i32> = TtlCache::new(Duration::from_secs(60));
        let calls = Arc::new(AtomicUsize::new(0));

        for _ in 0..2 {
            let calls = calls.clone();
            let res = cache
                .get_or_try_init("k".to_string(), move || async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err::<i32, &'static str>("boom")
                })
                .await;
            assert!(res.is_err());
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2, "failures aren't cached");
    }
}
