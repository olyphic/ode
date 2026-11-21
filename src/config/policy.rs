//! Application-owned logging and disk-media retention settings.
use std::path::PathBuf;
use std::time::Duration;

use matrix_sdk::media::MediaRetentionPolicy;
use serde::de::Error;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Logging {
    pub level: Option<String>,
    pub max_files: Option<usize>,
    pub directory: Option<String>,
}

#[derive(Clone, Debug)]
pub struct LoggingValues {
    pub level: String,
    pub max_files: usize,
    pub directory: PathBuf,
}

impl Logging {
    pub(super) fn merge(self, other: Self) -> Self {
        Self {
            level: self.level.or(other.level),
            max_files: self.max_files.or(other.max_files),
            directory: self.directory.or(other.directory),
        }
    }

    pub(crate) fn values(self) -> Result<LoggingValues, String> {
        let level = self.level.unwrap_or_else(|| "off".into());
        tracing_subscriber::EnvFilter::try_new(&level)
            .map_err(|_| "Invalid logging.level filter".to_owned())?;
        let max_files = self.max_files.unwrap_or(7);
        if max_files == 0 {
            return Err("logging.max_files must be greater than zero".into());
        }
        let directory = match self.directory {
            Some(value) => {
                PathBuf::from(
                    shellexpand::full(&value)
                        .map_err(|_| "Unable to expand logging.directory".to_owned())?
                        .as_ref(),
                )
            },
            None => {
                dirs::cache_dir()
                    .ok_or_else(|| {
                        "No cache directory found; configure logging.directory".to_owned()
                    })?
                    .join("ode/logs")
            },
        };
        Ok(LoggingValues { level, max_files, directory })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheSize {
    Bytes(u64),
    Unlimited,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheIdle {
    Duration(Duration),
    Unlimited,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CacheCleanup {
    Duration(Duration),
    Disabled,
}

fn quantity(value: &str, units: &[(&str, u64)], label: &str) -> Result<u64, String> {
    let value = value.trim();
    let split = value
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(value.len());
    let number: u64 = value[..split]
        .parse()
        .map_err(|_| format!("{label} must be a positive integer followed by a unit"))?;
    let unit = value[split..].trim();
    let multiplier = units
        .iter()
        .find_map(|(name, multiplier)| (*name == unit).then_some(*multiplier))
        .ok_or_else(|| format!("Unsupported {label} unit"))?;
    number
        .checked_mul(multiplier)
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("{label} must be greater than zero and fit in 64 bits"))
}

fn size(value: &str) -> Result<u64, String> {
    quantity(
        value,
        &[
            ("B", 1),
            ("KB", 1_000),
            ("MB", 1_000_000),
            ("GB", 1_000_000_000),
            ("KiB", 1024),
            ("MiB", 1024 * 1024),
            ("GiB", 1024 * 1024 * 1024),
        ],
        "cache size",
    )
}

fn duration(value: &str) -> Result<Duration, String> {
    quantity(
        value,
        &[
            ("s", 1),
            ("m", 60),
            ("h", 3600),
            ("d", 86400),
            ("w", 604800),
        ],
        "cache duration",
    )
    .map(Duration::from_secs)
}

impl<'de> Deserialize<'de> for CacheSize {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value == "unlimited" {
            Ok(Self::Unlimited)
        } else {
            size(&value).map(Self::Bytes).map_err(D::Error::custom)
        }
    }
}

impl<'de> Deserialize<'de> for CacheIdle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value == "unlimited" {
            Ok(Self::Unlimited)
        } else {
            duration(&value).map(Self::Duration).map_err(D::Error::custom)
        }
    }
}

impl<'de> Deserialize<'de> for CacheCleanup {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value == "disabled" {
            Ok(Self::Disabled)
        } else {
            duration(&value).map(Self::Duration).map_err(D::Error::custom)
        }
    }
}

/// Optional settings inherit application defaults individually, not SDK defaults.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CachePolicy {
    pub max_size: Option<CacheSize>,
    pub max_file_size: Option<CacheSize>,
    pub max_idle: Option<CacheIdle>,
    pub cleanup_interval: Option<CacheCleanup>,
}

impl CachePolicy {
    pub(super) fn merge(self, other: Self) -> Self {
        Self {
            max_size: self.max_size.or(other.max_size),
            max_file_size: self.max_file_size.or(other.max_file_size),
            max_idle: self.max_idle.or(other.max_idle),
            cleanup_interval: self.cleanup_interval.or(other.cleanup_interval),
        }
    }

    pub(crate) fn values(self) -> MediaRetentionPolicy {
        let bytes = |value| {
            match value {
                CacheSize::Bytes(value) => Some(value),
                CacheSize::Unlimited => None,
            }
        };
        let mut policy = MediaRetentionPolicy::default();
        policy.max_cache_size = bytes(self.max_size.unwrap_or(CacheSize::Bytes(400 * 1024 * 1024)));
        policy.max_file_size =
            bytes(self.max_file_size.unwrap_or(CacheSize::Bytes(20 * 1024 * 1024)));
        policy.last_access_expiry = match self
            .max_idle
            .unwrap_or(CacheIdle::Duration(Duration::from_secs(60 * 86400)))
        {
            CacheIdle::Duration(value) => Some(value),
            CacheIdle::Unlimited => None,
        };
        policy.cleanup_frequency = match self
            .cleanup_interval
            .unwrap_or(CacheCleanup::Duration(Duration::from_secs(86400)))
        {
            CacheCleanup::Duration(value) => Some(value),
            CacheCleanup::Disabled => None,
        };
        policy
    }

    pub(crate) fn inspection(self) -> Value {
        let values = self.values();
        let size = |value: Option<u64>| {
            value.map_or_else(
                || "unlimited".into(),
                |value| {
                    if value % (1024 * 1024) == 0 {
                        format!("{}MiB", value / (1024 * 1024))
                    } else {
                        format!("{value}B")
                    }
                },
            )
        };
        let duration = |value: Option<Duration>, absent: &str| {
            value.map_or_else(
                || absent.to_owned(),
                |value| {
                    if value.as_secs() % 86400 == 0 {
                        format!("{}d", value.as_secs() / 86400)
                    } else {
                        format!("{}s", value.as_secs())
                    }
                },
            )
        };
        json!({
            "max_size": size(values.max_cache_size),
            "max_file_size": size(values.max_file_size),
            "max_idle": duration(values.last_access_expiry, "unlimited"),
            "cleanup_interval": duration(values.cleanup_frequency, "disabled"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_policy_retains_all_other_application_limits() {
        let policy: CachePolicy = toml::from_str("max_size = '1GiB'").unwrap();
        let effective = policy.values();
        assert_eq!(effective.max_cache_size, Some(1024 * 1024 * 1024));
        assert_eq!(effective.max_file_size, Some(20 * 1024 * 1024));
        assert_eq!(effective.last_access_expiry, Some(Duration::from_secs(60 * 86400)));
        assert_eq!(effective.cleanup_frequency, Some(Duration::from_secs(86400)));
    }

    #[test]
    fn policy_overrides_merge_and_opt_out_explicitly() {
        let global: CachePolicy = toml::from_str("max_size = '1GiB'\nmax_idle = '7d'").unwrap();
        let profile: CachePolicy =
            toml::from_str("max_file_size = 'unlimited'\ncleanup_interval = 'disabled'").unwrap();
        let effective = profile.merge(global).values();
        assert_eq!(effective.max_cache_size, Some(1024 * 1024 * 1024));
        assert_eq!(effective.max_file_size, None);
        assert_eq!(effective.last_access_expiry, Some(Duration::from_secs(7 * 86400)));
        assert_eq!(effective.cleanup_frequency, None);
    }

    #[test]
    fn invalid_policy_units_values_and_sdk_structures_are_rejected() {
        for source in [
            "max_size = '0MiB'",
            "max_idle = '-1d'",
            "max_idle = 'disabled'",
            "cleanup_interval = 'unlimited'",
            "max_cache_size = 1",
            "max_idle = { secs = 1, nanos = 0 }",
            "max_size = '18446744073709551615GiB'",
        ] {
            assert!(toml::from_str::<CachePolicy>(source).is_err(), "{source}");
        }
    }

    #[test]
    fn logging_has_process_defaults_and_validates_without_writes() {
        let values = Logging::default().values().unwrap();
        assert_eq!(values.level, "off");
        assert_eq!(values.max_files, 7);
        assert!(Logging { max_files: Some(0), ..Default::default() }.values().is_err());
    }
}
