//! Bounds for loaded conversation history, distinct from SDK disk/media cache policy.
use serde::de::Error;
use serde::{Deserialize, Deserializer};

pub const MIN_WINDOW_EVENTS: usize = 256;
pub const MAX_WINDOW_EVENTS: usize = 65_535;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryPolicy {
    pub window_events: usize,
    /// Total full-history room models, including the active room. Pending sends are separate.
    pub cached_rooms: usize,
}

impl Default for HistoryPolicy {
    fn default() -> Self {
        Self { window_events: 2_000, cached_rooms: 8 }
    }
}

fn window_events<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
    let value = Option::<usize>::deserialize(deserializer)?;
    if value.is_some_and(|value| !(MIN_WINDOW_EVENTS..=MAX_WINDOW_EVENTS).contains(&value)) {
        return Err(D::Error::custom("history.window_events must be between 256 and 65535"));
    }
    Ok(value)
}

fn cached_rooms<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
    let value = Option::<usize>::deserialize(deserializer)?;
    if value.is_some_and(|value| !(1..=1_024).contains(&value)) {
        return Err(D::Error::custom("history.cached_rooms must be between 1 and 1024"));
    }
    Ok(value)
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistorySettings {
    #[serde(default, deserialize_with = "window_events")]
    pub window_events: Option<usize>,
    #[serde(default, deserialize_with = "cached_rooms")]
    pub cached_rooms: Option<usize>,
}

impl HistorySettings {
    pub(super) fn merge(self, other: Self) -> Self {
        Self {
            window_events: self.window_events.or(other.window_events),
            cached_rooms: self.cached_rooms.or(other.cached_rooms),
        }
    }

    pub(super) fn values(self) -> HistoryPolicy {
        let defaults = HistoryPolicy::default();
        HistoryPolicy {
            window_events: self.window_events.unwrap_or(defaults.window_events),
            cached_rooms: self.cached_rooms.unwrap_or(defaults.cached_rooms),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_counts_are_strict_and_merge_by_property() {
        for source in [
            "window_events = 0",
            "window_events = 255",
            "window_events = 65536",
            "cached_rooms = 0",
            "cached_rooms = 1025",
            "window_events = 'unlimited'",
            "extra = 1",
        ] {
            assert!(toml::from_str::<HistorySettings>(source).is_err(), "{source}");
        }
        let local: HistorySettings = toml::from_str("cached_rooms = 3").unwrap();
        let global: HistorySettings =
            toml::from_str("window_events = 512\ncached_rooms = 8").unwrap();
        assert_eq!(local.merge(global).values(), HistoryPolicy {
            window_events: 512,
            cached_rooms: 3
        });
        assert_eq!(HistorySettings::default().values(), HistoryPolicy::default());
    }
}
