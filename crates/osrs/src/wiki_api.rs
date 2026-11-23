//! Port of `backend/src/wiki/api.ts`: the OSRS Wiki's MediaWiki API, used by the mirror's sync
//! (#91) and change checks. Lives in the `osrs` crate (not `wiki`, which doesn't exist yet) per
//! issue #85, since the sync and golden tools build on it.

use std::collections::HashMap;
use std::time::Duration;

use async_stream::try_stream;
use futures_core::Stream;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `Record<string, string>` in the TS source.
pub type Params = HashMap<String, String>;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Wiki API: {0}")]
    Api(String),
    #[error("Wiki API returned HTTP {0}")]
    Http(u16),
    #[error(transparent)]
    Reqwest(#[from] reqwest::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

/// GETs the wiki API with `action=query&format=json&formatversion=2&maxlag=5` plus `params`
/// (later keys win on a clash, matching the TS object spread), retrying 429/5xx responses and
/// the API's own `maxlag` business-logic error.
pub async fn api<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    user_agent: &str,
    wiki_base_url: &str,
    params: &Params,
) -> Result<T, ApiError> {
    let url = reqwest::Url::parse(&format!("{wiki_base_url}/api.php")).unwrap();
    let mut defaults: Vec<(String, String)> = vec![
        ("action".into(), "query".into()),
        ("format".into(), "json".into()),
        ("formatversion".into(), "2".into()),
        ("maxlag".into(), "5".into()),
    ];
    for (k, v) in params {
        if let Some(existing) = defaults.iter_mut().find(|(key, _)| key == k) {
            existing.1 = v.clone();
        } else {
            defaults.push((k.clone(), v.clone()));
        }
    }

    let mut attempt: u32 = 0;
    loop {
        let mut url = url.clone();
        url.query_pairs_mut().extend_pairs(&defaults);
        let res = client
            .get(url)
            .header("User-Agent", user_agent)
            .send()
            .await?;
        let status = res.status();
        let retryable = status.as_u16() == 429 || status.as_u16() >= 500;
        if status.is_success() {
            let body: Value = res.json().await?;
            let error = body.get("error");
            let code = error.and_then(|e| e.get("code")).and_then(|c| c.as_str());
            if code == Some("maxlag") && attempt < 6 {
                attempt += 1;
                sleep(Duration::from_secs(5)).await;
                continue;
            }
            if let Some(err) = error {
                let info = err
                    .get("info")
                    .and_then(|i| i.as_str())
                    .unwrap_or("unknown error")
                    .to_string();
                return Err(ApiError::Api(info));
            }
            return Ok(serde_json::from_value(body)?);
        }
        if !retryable || attempt >= 5 {
            return Err(ApiError::Http(status.as_u16()));
        }
        let retry_after = res
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        let delay = retry_after
            .filter(|s| *s > 0)
            .map(Duration::from_secs)
            .unwrap_or_else(|| Duration::from_millis(2000 * 2u64.pow(attempt)));
        sleep(delay).await;
        attempt += 1;
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Revision {
    pub revid: u64,
    pub slots: RevisionSlots,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RevisionSlots {
    pub main: RevisionMain,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RevisionMain {
    pub content: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TitleRef {
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiPage {
    pub pageid: Option<u64>,
    pub title: String,
    #[serde(default)]
    pub missing: Option<bool>,
    #[serde(default)]
    pub redirect: Option<bool>,
    /// With `prop=info`.
    #[serde(default)]
    pub lastrevid: Option<u64>,
    #[serde(default)]
    pub revisions: Option<Vec<Revision>>,
    #[serde(default)]
    pub categories: Option<Vec<TitleRef>>,
    /// Titles that redirect to this page.
    #[serde(default)]
    pub redirects: Option<Vec<TitleRef>>,
}

#[derive(Debug, Clone, Deserialize)]
struct QueryEnvelope {
    #[serde(default)]
    query: Option<QueryBody>,
    #[serde(rename = "continue", default)]
    continue_: Option<Params>,
    #[serde(default)]
    batchcomplete: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct QueryBody {
    #[serde(default)]
    pages: Option<Vec<ApiPage>>,
}

#[derive(Debug, Clone)]
pub struct PageBatch {
    pub pages: Vec<ApiPage>,
    pub next: Option<Params>,
}

/// `pageid`, falling back to `title` — the same dedupe key `queryPages` uses to merge a page's
/// fields across responses in the same batch.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PageKey {
    Id(u64),
    Title(String),
}

fn page_key(page: &ApiPage) -> PageKey {
    match page.pageid {
        Some(id) => PageKey::Id(id),
        None => PageKey::Title(page.title.clone()),
    }
}

/// Runs a query and all its continuations, yielding each complete batch of pages along with the
/// continuation that picks up after it (`None` after the last), so a long run can resume. A
/// batch can span several responses when one page's categories spill over.
pub fn query_pages<'a>(
    client: &'a reqwest::Client,
    user_agent: &'a str,
    wiki_base_url: &'a str,
    params: Params,
    from: Params,
) -> impl Stream<Item = Result<PageBatch, ApiError>> + 'a {
    try_stream! {
        let mut cont = from;
        let mut order: Vec<PageKey> = Vec::new();
        let mut batch: HashMap<PageKey, ApiPage> = HashMap::new();

        loop {
            let mut query = params.clone();
            query.extend(cont.clone());
            let res: QueryEnvelope = api(client, user_agent, wiki_base_url, &query).await?;

            for page in res.query.and_then(|q| q.pages).unwrap_or_default() {
                let key = page_key(&page);
                match batch.get_mut(&key) {
                    None => {
                        order.push(key.clone());
                        batch.insert(key, page);
                    }
                    Some(seen) => {
                        if let Some(more) = page.categories {
                            seen.categories.get_or_insert_with(Vec::new).extend(more);
                        }
                        if let Some(more) = page.redirects {
                            seen.redirects.get_or_insert_with(Vec::new).extend(more);
                        }
                        if seen.revisions.is_none() {
                            seen.revisions = page.revisions;
                        }
                    }
                }
            }

            if res.batchcomplete {
                let pages = order.drain(..).map(|k| batch.remove(&k).unwrap()).collect();
                yield PageBatch { pages, next: res.continue_.clone() };
                batch = HashMap::new();
            }

            match res.continue_ {
                None => break,
                Some(next) => {
                    cont = next;
                    sleep(Duration::from_millis(150)).await;
                }
            }
        }

        if !order.is_empty() {
            let pages = order.drain(..).map(|k| batch.remove(&k).unwrap()).collect();
            yield PageBatch { pages, next: None };
        }
    }
}

#[derive(Debug, Deserialize)]
struct RecentChangesResponse {
    query: RecentChangesQuery,
}
#[derive(Debug, Deserialize)]
struct RecentChangesQuery {
    recentchanges: Vec<RecentChange>,
}
#[derive(Debug, Deserialize)]
struct RecentChange {
    revid: u64,
}

/// The newest revision id on the whole wiki. Revision ids only go up, so pages edited later have
/// higher ones.
pub async fn latest_revid(
    client: &reqwest::Client,
    user_agent: &str,
    wiki_base_url: &str,
) -> Result<u64, ApiError> {
    let mut params = Params::new();
    params.insert("list".into(), "recentchanges".into());
    params.insert("rctype".into(), "edit|new".into());
    params.insert("rclimit".into(), "1".into());
    params.insert("rcprop".into(), "ids".into());
    let res: RecentChangesResponse = api(client, user_agent, wiki_base_url, &params).await?;
    Ok(res
        .query
        .recentchanges
        .first()
        .map(|c| c.revid)
        .unwrap_or(0))
}

#[derive(Debug, Deserialize)]
struct SiteInfoResponse {
    query: SiteInfoQuery,
}
#[derive(Debug, Deserialize)]
struct SiteInfoQuery {
    statistics: SiteStatistics,
}
#[derive(Debug, Deserialize)]
struct SiteStatistics {
    articles: u64,
}

/// Roughly how many content pages the wiki has, for estimating a full download's progress.
pub async fn article_count(
    client: &reqwest::Client,
    user_agent: &str,
    wiki_base_url: &str,
) -> Option<u64> {
    let mut params = Params::new();
    params.insert("meta".into(), "siteinfo".into());
    params.insert("siprop".into(), "statistics".into());
    let res: Result<SiteInfoResponse, ApiError> =
        api(client, user_agent, wiki_base_url, &params).await;
    res.ok().map(|r| r.query.statistics.articles)
}
