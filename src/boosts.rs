use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub struct BoostStatus {
    #[serde(rename = "premium_tier")]
    pub level: Option<u8>,
    #[serde(rename = "premium_subscription_count")]
    pub count: Option<u64>,
    #[serde(rename = "premium_progress_bar_enabled")]
    pub show_in_header: Option<bool>,
}

impl BoostStatus {
    pub fn update(&mut self, data: &Value) -> bool {
        let old = self.clone();
        let value = |key: &str| data.get(key).or_else(|| data["properties"].get(key));
        if let Some(level) = value("premium_tier") {
            self.level = level.as_u64().and_then(|level| u8::try_from(level).ok());
        }
        if let Some(count) = value("premium_subscription_count") {
            self.count = count.as_u64();
        }
        if let Some(enabled) = value("premium_progress_bar_enabled") {
            self.show_in_header = enabled.as_bool();
        }
        *self != old
    }

    pub fn summary(&self) -> String {
        let tier = self.level.map(|level| {
            if level == 0 {
                "No boost level".to_owned()
            } else {
                format!("Level {level}")
            }
        });
        let count = self
            .count
            .map(|count| format!("{count} {}", if count == 1 { "boost" } else { "boosts" }));
        match (tier, count) {
            (Some(tier), Some(count)) => format!("{tier} · {count}"),
            (Some(tier), None) => tier,
            (None, Some(count)) => count,
            (None, None) => "Boost status unavailable".to_owned(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct GuildBooster {
    pub user_id: String,
    pub user: Option<crate::model::User>,
    #[serde(default)]
    pub ended: bool,
    pub pause_ends_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BoostSlot {
    pub id: String,
    #[serde(default)]
    pub canceled: bool,
    pub cooldown_ends_at: Option<String>,
    pub premium_guild_subscription: Option<AppliedBoost>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AppliedBoost {
    pub guild_id: String,
    #[serde(default)]
    pub ended: bool,
    pub ends_at: Option<String>,
    pub pause_ends_at: Option<String>,
}

impl BoostSlot {
    pub fn available(&self, now: chrono::DateTime<chrono::Utc>) -> bool {
        if self.canceled || self.premium_guild_subscription.is_some() {
            return false;
        }
        self.cooldown_ends_at.as_deref().is_none_or(|time| {
            chrono::DateTime::parse_from_rfc3339(time).is_ok_and(|end| end <= now)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn guild_boost_updates_preserve_values_missing_from_partial_events() {
        let mut status = BoostStatus::default();
        assert!(status.update(&json!({"properties":{
            "premium_tier":2,"premium_subscription_count":8,"premium_progress_bar_enabled":true
        }})));
        assert_eq!(status.summary(), "Level 2 · 8 boosts");
        assert!(status.update(&json!({"premium_progress_bar_enabled":false})));
        assert_eq!(status.show_in_header, Some(false));
        assert_eq!(status.count, Some(8));
        assert!(!status.update(&json!({"name":"renamed"})));
        assert_eq!(BoostStatus::default().summary(), "Boost status unavailable");
    }

    #[test]
    fn only_uncancelled_unassigned_slots_outside_cooldown_can_be_applied() {
        let now: chrono::DateTime<chrono::Utc> = "2026-01-02T00:00:00Z".parse().unwrap();
        let mut slot: BoostSlot =
            serde_json::from_value(json!({"id":"1","canceled":false})).unwrap();
        assert!(slot.available(now));
        slot.cooldown_ends_at = Some("2026-01-03T00:00:00Z".into());
        assert!(!slot.available(now));
        slot.cooldown_ends_at = None;
        slot.canceled = true;
        assert!(!slot.available(now));
        slot.canceled = false;
        slot.premium_guild_subscription =
            Some(serde_json::from_value(json!({"guild_id":"2"})).unwrap());
        assert!(!slot.available(now));
    }
}
