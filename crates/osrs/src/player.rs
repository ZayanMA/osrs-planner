//! Port of `backend/src/osrs/player.ts`: Hiscores plus WikiSync, merged into one [`Player`],
//! with WikiSync's quest and diary data optional, and the Quest State Exporter file (if present
//! and newer) winning over WikiSync's quest list.

use indexmap::IndexMap;

use serde::{Deserialize, Serialize};

use crate::http::{HttpError, get_json};
use crate::questexport;
use crate::{OsrsError, js_url};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct HiscoreSkill {
    name: String,
    level: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct HiscoreActivity {
    name: String,
    score: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct HiscoreResponse {
    name: String,
    skills: Vec<HiscoreSkill>,
    activities: Vec<HiscoreActivity>,
}

/// 0 = not started, 1 = in progress, 2 = complete, matching the TS `0 | 1 | 2` union.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "u8")]
enum QuestStatus {
    NotStarted,
    InProgress,
    Complete,
}

impl TryFrom<u8> for QuestStatus {
    type Error = String;
    fn try_from(v: u8) -> Result<Self, String> {
        match v {
            0 => Ok(QuestStatus::NotStarted),
            1 => Ok(QuestStatus::InProgress),
            2 => Ok(QuestStatus::Complete),
            other => Err(format!("invalid quest status {other}")),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct AchievementDiaryTier {
    complete: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct WikiSyncResponse {
    username: String,
    timestamp: String,
    quests: IndexMap<String, QuestStatus>,
    achievement_diaries: IndexMap<String, IndexMap<String, AchievementDiaryTier>>,
    levels: IndexMap<String, i64>,
}

/// `{ completed, inProgress, notStarted }`: the same shape used both inside [`questexport::QuestExport`]
/// and as [`Player::quests`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestLists {
    pub completed: Vec<String>,
    pub in_progress: Vec<String>,
    pub not_started: Vec<String>,
}

/// Which source the quest lists came from: the more recently updated of the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum QuestsSource {
    #[serde(rename = "quest-state-exporter")]
    QuestStateExporter,
    #[serde(rename = "wikisync")]
    Wikisync,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerSources {
    pub hiscores: bool,
    pub wikisync: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wikisync_updated: Option<String>,
    /// The Quest State Exporter plugin's file was found on this machine.
    pub quest_export: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quest_export_updated: Option<String>,
    pub quests: Option<QuestsSource>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerActivity {
    pub name: String,
    pub score: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Player {
    pub username: String,
    pub levels: IndexMap<String, i64>,
    pub combat_level: i64,
    pub total_level: i64,
    pub sources: PlayerSources,
    /// `null` without quest data from either the Quest State Exporter or the WikiSync RuneLite plugin.
    pub quests: Option<QuestLists>,
    pub diaries: Option<IndexMap<String, Vec<String>>>,
    pub activities: Vec<PlayerActivity>,
}

/// Same formula as the TS `combatLevel()`.
pub fn combat_level(levels: &IndexMap<String, i64>) -> i64 {
    let get = |s: &str| *levels.get(s).unwrap_or(&1) as f64;
    let base = 0.25 * (get("Defence") + get("Hitpoints").max(10.0) + (get("Prayer") / 2.0).floor());
    let melee = 0.325 * (get("Attack") + get("Strength"));
    let range = 0.325 * (3.0 * get("Ranged") / 2.0).floor();
    let mage = 0.325 * (3.0 * get("Magic") / 2.0).floor();
    (base + melee.max(range).max(mage)).floor() as i64
}

impl crate::OsrsContext {
    async fn fetch_hiscores(&self, username: &str) -> Result<Option<HiscoreResponse>, OsrsError> {
        self.hiscores_cache
            .get_or_try_init(username.to_string(), || async {
                let url = format!(
                    "{}/m=hiscore_oldschool/index_lite.json?player={}",
                    self.hiscores_base_url,
                    js_url::encode_uri_component(username)
                );
                match get_json::<HiscoreResponse>(&self.http, &self.user_agent, &url).await {
                    Ok(v) => Ok(Some(v)),
                    Err(HttpError::NotFound(_)) => Ok(None),
                    Err(err) => Err(OsrsError::from(err)),
                }
            })
            .await
    }

    async fn fetch_wikisync(&self, username: &str) -> Result<Option<WikiSyncResponse>, OsrsError> {
        self.wikisync_cache
            .get_or_try_init(username.to_string(), || async {
                let url = format!(
                    "{}/runelite/player/{}/STANDARD",
                    self.wikisync_base_url,
                    js_url::encode_uri_component(username)
                );
                let res = self
                    .http
                    .get(&url)
                    .header("User-Agent", &self.user_agent)
                    .send()
                    .await
                    .map_err(HttpError::from)?;
                // Players who've never synced get HTTP 400 with code NO_USER_DATA, not a 404.
                if res.status().as_u16() == 400 || res.status().as_u16() == 404 {
                    return Ok(None);
                }
                if !res.status().is_success() {
                    return Err(OsrsError::from(HttpError::Message(format!(
                        "HTTP {} from WikiSync",
                        res.status().as_u16()
                    ))));
                }
                let value: serde_json::Value = res.json().await.map_err(HttpError::from)?;
                if !value.get("quests").is_some_and(|q| !q.is_null()) {
                    return Ok(None);
                }
                let data: WikiSyncResponse = serde_json::from_value(value)
                    .map_err(|e| OsrsError::from(HttpError::Message(e.to_string())))?;
                Ok(Some(data))
            })
            .await
    }

    /// Port of `getPlayer`.
    pub async fn get_player(&self, username: &str) -> Result<Option<Player>, OsrsError> {
        let name = username.trim();
        let (hs, ws, qe) = tokio::join!(
            self.fetch_hiscores(name),
            self.fetch_wikisync(name),
            questexport::read_quest_export(&self.runelite_dir, name),
        );
        let hs = hs?;
        let ws = ws?;
        if hs.is_none() && ws.is_none() && qe.is_none() {
            return Ok(None);
        }

        // Hiscores omit skills below the ranking cutoff (level -1); WikiSync fills those gaps.
        let mut levels: IndexMap<String, i64> =
            ws.as_ref().map(|w| w.levels.clone()).unwrap_or_default();
        for skill in hs.as_ref().map(|h| h.skills.as_slice()).unwrap_or(&[]) {
            if skill.name != "Overall" && skill.level > 0 {
                levels.insert(skill.name.clone(), skill.level);
            }
        }
        levels.shift_remove("Overall");
        levels.entry("Hitpoints".to_string()).or_insert(10);
        if levels.get("Hitpoints") == Some(&0) {
            levels.insert("Hitpoints".to_string(), 10);
        }

        let ws_quests = ws.as_ref().map(|w| {
            let by_status = |status: QuestStatus| {
                w.quests
                    .iter()
                    .filter(|(q, v)| **v == status && q.as_str() != ".")
                    .map(|(q, _)| q.clone())
                    .collect::<Vec<_>>()
            };
            QuestLists {
                completed: by_status(QuestStatus::Complete),
                in_progress: by_status(QuestStatus::InProgress),
                not_started: by_status(QuestStatus::NotStarted),
            }
        });

        // Both plugins report RuneLite's quest names, so whichever saw the game last wins: the
        // local file is near-live, but WikiSync can be newer after playing on another computer.
        let use_export = qe.is_some()
            && match &ws {
                None => true,
                Some(w) => newer_or_equal(&qe.as_ref().unwrap().timestamp, &w.timestamp),
            };
        let quests = if use_export {
            qe.as_ref().map(|e| e.quests.clone())
        } else {
            ws_quests
        };

        let diaries = ws.as_ref().map(|w| {
            w.achievement_diaries
                .iter()
                .map(|(area, tiers)| {
                    let complete: Vec<String> = tiers
                        .iter()
                        .filter(|(_, t)| t.complete)
                        .map(|(tier, _)| tier.clone())
                        .collect();
                    (area.clone(), complete)
                })
                .collect::<IndexMap<_, _>>()
        });

        let total_level: i64 = levels.values().sum();
        let activities: Vec<PlayerActivity> = hs
            .as_ref()
            .map(|h| h.activities.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter(|a| a.score > 0)
            .map(|a| PlayerActivity {
                name: a.name.clone(),
                score: a.score,
            })
            .collect();

        let username_out = hs
            .as_ref()
            .map(|h| h.name.clone())
            .or_else(|| ws.as_ref().map(|w| w.username.clone()))
            .unwrap_or_else(|| name.to_string());

        Ok(Some(Player {
            username: username_out,
            combat_level: combat_level(&levels),
            total_level,
            sources: PlayerSources {
                hiscores: hs.is_some(),
                wikisync: ws.is_some(),
                wikisync_updated: ws.as_ref().map(|w| w.timestamp.clone()),
                quest_export: qe.is_some(),
                quest_export_updated: qe.as_ref().map(|e| e.timestamp.clone()),
                quests: if use_export {
                    Some(QuestsSource::QuestStateExporter)
                } else if ws.is_some() {
                    Some(QuestsSource::Wikisync)
                } else {
                    None
                },
            },
            quests,
            diaries,
            activities,
            levels,
        }))
    }
}

/// `Date.parse(a) >= Date.parse(b)`. JS's `Date.parse` returns `NaN` for an unparseable string,
/// and any comparison with `NaN` is `false`; matched here by treating a parse failure on either
/// side as "not newer or equal".
fn newer_or_equal(a: &str, b: &str) -> bool {
    match (parse_date_ms(a), parse_date_ms(b)) {
        (Some(a), Some(b)) => a >= b,
        _ => false,
    }
}

fn parse_date_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combat_level_matches_ts_formula() {
        let mut levels = IndexMap::new();
        for (name, level) in [
            ("Attack", 99),
            ("Strength", 99),
            ("Defence", 99),
            ("Hitpoints", 99),
            ("Prayer", 99),
            ("Ranged", 99),
            ("Magic", 99),
        ] {
            levels.insert(name.to_string(), level);
        }
        assert_eq!(combat_level(&levels), 126);
    }

    #[test]
    fn combat_level_defaults_missing_skills_to_1_and_hitpoints_floor_to_10() {
        let levels = IndexMap::new();
        // base = 0.25*(1 + max(1,10) + floor(1/2)) = 0.25*11 = 2.75
        // melee = 0.325*(1+1) = 0.65; floor(2.75+0.65) = 3
        assert_eq!(combat_level(&levels), 3);
    }

    #[test]
    fn newer_or_equal_is_false_on_unparseable_timestamps() {
        assert!(!newer_or_equal("not-a-date", "2024-01-01T00:00:00Z"));
        assert!(!newer_or_equal("2024-01-01T00:00:00Z", "not-a-date"));
    }

    #[test]
    fn newer_or_equal_compares_instants() {
        assert!(newer_or_equal(
            "2024-01-02T00:00:00Z",
            "2024-01-01T00:00:00Z"
        ));
        assert!(!newer_or_equal(
            "2024-01-01T00:00:00Z",
            "2024-01-02T00:00:00Z"
        ));
        assert!(newer_or_equal(
            "2024-01-01T00:00:00Z",
            "2024-01-01T00:00:00Z"
        ));
    }
}
