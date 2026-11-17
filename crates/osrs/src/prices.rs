//! Port of `backend/src/osrs/prices.ts`: the real-time GE prices API, with the same caching.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::OsrsError;
use crate::http::get_json;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct MappingItem {
    id: u32,
    name: String,
    members: bool,
    limit: Option<u32>,
    highalch: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct LatestPrice {
    high: Option<u64>,
    low: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct LatestResponse {
    data: HashMap<String, LatestPrice>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct HourlyVolume {
    #[serde(rename = "highPriceVolume")]
    high_price_volume: u64,
    #[serde(rename = "lowPriceVolume")]
    low_price_volume: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct HourlyResponse {
    data: HashMap<String, HourlyVolume>,
}

/// Each item's current GE price, by its exact (lowercased) name.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ItemPrice {
    pub name: String,
    pub id: u32,
    pub price: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PriceLookup {
    pub id: u32,
    pub name: String,
    pub url: String,
    pub members: bool,
    pub instant_buy: Option<u64>,
    pub instant_sell: Option<u64>,
    pub traded_last_hour: u64,
    pub ge_buy_limit_per4h: Option<u32>,
    pub high_alch: Option<u64>,
}

impl crate::OsrsContext {
    fn mapping_url(&self) -> String {
        format!("{}/api/v1/osrs/mapping", self.prices_base_url)
    }
    fn latest_url(&self) -> String {
        format!("{}/api/v1/osrs/latest", self.prices_base_url)
    }
    fn hourly_url(&self) -> String {
        format!("{}/api/v1/osrs/1h", self.prices_base_url)
    }

    async fn get_mapping(&self) -> Result<std::sync::Arc<Vec<MappingItem>>, OsrsError> {
        self.prices_mapping_cache
            .get_or_try_init((), || async {
                let items: Vec<MappingItem> =
                    get_json(&self.http, &self.user_agent, &self.mapping_url())
                        .await
                        .map_err(OsrsError::from)?;
                Ok(std::sync::Arc::new(items))
            })
            .await
    }

    async fn get_latest(&self) -> Result<std::sync::Arc<LatestResponse>, OsrsError> {
        self.prices_latest_cache
            .get_or_try_init((), || async {
                let data: LatestResponse =
                    get_json(&self.http, &self.user_agent, &self.latest_url())
                        .await
                        .map_err(OsrsError::from)?;
                Ok(std::sync::Arc::new(data))
            })
            .await
    }

    async fn get_hourly(&self) -> Result<std::sync::Arc<HourlyResponse>, OsrsError> {
        self.prices_hourly_cache
            .get_or_try_init((), || async {
                let data: HourlyResponse =
                    get_json(&self.http, &self.user_agent, &self.hourly_url())
                        .await
                        .map_err(OsrsError::from)?;
                Ok(std::sync::Arc::new(data))
            })
            .await
    }

    /// Port of `pricesByName`: each item's current GE price (instant-buy, else instant-sell) by
    /// exact name, ignoring case; items the GE doesn't trade are left out.
    pub async fn prices_by_name(
        &self,
        names: &[String],
    ) -> Result<HashMap<String, ItemPrice>, OsrsError> {
        let (mapping, latest) = tokio::try_join!(self.get_mapping(), self.get_latest())?;
        let by_name: HashMap<String, &MappingItem> =
            mapping.iter().map(|m| (m.name.to_lowercase(), m)).collect();
        let mut out = HashMap::new();
        for name in names {
            let key = name.to_lowercase();
            if let Some(item) = by_name.get(&key)
                && let Some(p) = latest.data.get(&item.id.to_string())
                && let Some(price) = p.high.or(p.low)
            {
                out.insert(
                    key,
                    ItemPrice {
                        name: item.name.clone(),
                        id: item.id,
                        price,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Port of `lookupPrice`.
    pub async fn lookup_price(&self, item_name: &str) -> Result<Option<PriceLookup>, OsrsError> {
        let mapping = self.get_mapping().await?;
        let q = item_name.trim().to_lowercase();
        let item = mapping
            .iter()
            .find(|m| m.name.to_lowercase() == q)
            .or_else(|| {
                mapping
                    .iter()
                    .find(|m| m.name.to_lowercase().starts_with(&q))
            })
            .or_else(|| mapping.iter().find(|m| m.name.to_lowercase().contains(&q)));
        let Some(item) = item else {
            return Ok(None);
        };

        let (latest, hourly) = tokio::try_join!(self.get_latest(), self.get_hourly())?;
        let price = latest.data.get(&item.id.to_string());
        let vol = hourly.data.get(&item.id.to_string());
        Ok(Some(PriceLookup {
            id: item.id,
            name: item.name.clone(),
            url: format!("{}/osrs/item/{}", self.prices_base_url, item.id),
            members: item.members,
            instant_buy: price.and_then(|p| p.high),
            instant_sell: price.and_then(|p| p.low),
            traded_last_hour: vol
                .map(|v| v.high_price_volume + v.low_price_volume)
                .unwrap_or(0),
            ge_buy_limit_per4h: item.limit,
            high_alch: item.highalch,
        }))
    }
}
