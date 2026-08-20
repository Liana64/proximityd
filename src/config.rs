use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug)]
pub struct Config {
    pub device: String,
    pub adapter: String,
    pub tuning: Tuning,
    pub actions: Actions,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tuning {
    pub poll_hz: f64,
    pub alpha: f64,
    pub rssi_low: f64,
    pub rssi_high: f64,
    pub hold_s: f64,
    pub warn_s: f64,
    pub grace_s: f64,
    pub cooldown_s: f64,
    pub retry_s: f64,
    pub status_s: f64,
    pub auto_arm: bool,
    pub require_encryption: bool,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            poll_hz: 2.0,
            alpha: 0.3,
            rssi_low: -75.0,
            rssi_high: -65.0,
            hold_s: 5.0,
            warn_s: 10.0,
            grace_s: 15.0,
            cooldown_s: 10.0,
            retry_s: 10.0,
            status_s: 2.0,
            auto_arm: false,
            require_encryption: false,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actions {
    pub weak: Action,
    pub lost: Action,
    pub warn: Option<Action>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Action {
    Builtin(Builtin),
    Custom(Vec<String>),
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Builtin {
    Lock,
    Suspend,
    Poweroff,
    None,
}

impl Action {
    pub fn destructive(&self) -> bool {
        matches!(self, Self::Builtin(Builtin::Poweroff) | Self::Custom(_))
    }
}

impl Config {
    pub fn load(explicit: Option<PathBuf>) -> Result<Self> {
        let path = explicit
            .or_else(default_path)
            .context("no config.toml in $XDG_CONFIG_HOME/proximityd or /etc/xdg/proximityd")?;
        let text = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let config = Self::parse(&text).with_context(|| path.display().to_string())?;
        config.validate()?;
        Ok(config)
    }

    fn parse(text: &str) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(text)?;
        let device = table.remove("device").context("device is required")?;
        let actions = table.remove("actions").context("[actions] is required")?;
        let adapter = table.remove("adapter");
        Ok(Self {
            device: device.try_into().context("device")?,
            adapter: adapter
                .map(|value| value.try_into().context("adapter"))
                .transpose()?
                .unwrap_or_else(default_adapter),
            tuning: toml::Value::Table(table).try_into().context("tuning")?,
            actions: actions.try_into().context("actions")?,
        })
    }

    fn validate(&self) -> Result<()> {
        let t = &self.tuning;
        ensure!(
            t.poll_hz.is_finite() && t.poll_hz > 0.0 && t.poll_hz <= 100.0,
            "poll_hz must be in (0, 100]"
        );
        ensure!(t.alpha > 0.0 && t.alpha <= 1.0, "alpha must be in (0, 1]");
        ensure!(
            t.rssi_low.is_finite() && t.rssi_high.is_finite() && t.rssi_low < t.rssi_high,
            "rssi_low must be below rssi_high, both finite"
        );
        let seconds = [
            ("hold_s", t.hold_s),
            ("warn_s", t.warn_s),
            ("grace_s", t.grace_s),
            ("cooldown_s", t.cooldown_s),
            ("retry_s", t.retry_s),
            ("status_s", t.status_s),
        ];
        for (name, value) in seconds {
            ensure!(
                value.is_finite() && value >= 0.0,
                "{name} must be finite and non-negative"
            );
        }
        ensure!(t.retry_s > 0.0, "retry_s must be positive");
        let delays = [
            ("weak", &self.actions.weak, t.warn_s),
            ("lost", &self.actions.lost, t.grace_s),
        ];
        for (name, action, delay) in delays {
            ensure!(
                !action.destructive() || delay >= 10.0,
                "actions.{name} is destructive; its delay must be at least 10s"
            );
        }
        let all = delays
            .map(|(_, a, _)| a)
            .into_iter()
            .chain(self.actions.warn.as_ref());
        for action in all {
            if let Action::Custom(argv) = action {
                ensure!(!argv.is_empty(), "custom action must not be empty");
            }
        }
        Ok(())
    }
}

impl Tuning {
    pub fn tick(&self) -> Duration {
        Duration::from_secs_f64(1.0 / self.poll_hz)
    }

    pub fn secs(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }
}

fn default_adapter() -> String {
    "hci0".into()
}

fn default_path() -> Option<PathBuf> {
    let user = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    user.into_iter()
        .chain([PathBuf::from("/etc/xdg")])
        .map(|dir| dir.join("proximityd/config.toml"))
        .find(|path| path.exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_config_with_defaults() {
        let config = Config::parse(
            r#"
            device = "AA:BB:CC:DD:EE:FF"
            [actions]
            weak = "lock"
            lost = "lock"
            "#,
        )
        .unwrap();
        config.validate().unwrap();
        assert_eq!(config.adapter, "hci0");
        assert_eq!(config.tuning.rssi_low, -75.0);
        assert!(matches!(
            config.actions.weak,
            Action::Builtin(Builtin::Lock)
        ));
        assert!(config.actions.warn.is_none());
    }

    #[test]
    fn integer_thresholds_and_custom_actions() {
        let config = Config::parse(
            r#"
            device = "AA:BB:CC:DD:EE:FF"
            rssi_low = -80
            grace_s = 30
            [actions]
            weak = "none"
            lost = ["systemctl", "hibernate"]
            warn = ["notify-send", "proximityd"]
            "#,
        )
        .unwrap();
        config.validate().unwrap();
        assert_eq!(config.tuning.rssi_low, -80.0);
        assert!(matches!(&config.actions.lost, Action::Custom(argv) if argv.len() == 2));
    }

    #[test]
    fn typo_key_is_rejected() {
        assert!(Config::parse(
            r#"
            device = "AA:BB:CC:DD:EE:FF"
            polll_hz = 2
            [actions]
            weak = "lock"
            lost = "lock"
            "#,
        )
        .is_err());
    }

    #[test]
    fn negative_and_infinite_tuning_rejected() {
        for bad in [
            "warn_s = -1",
            "poll_hz = inf",
            "poll_hz = 1e300",
            "grace_s = nan",
            "retry_s = 0",
        ] {
            let config = Config::parse(&format!(
                r#"
                device = "AA:BB:CC:DD:EE:FF"
                {bad}
                [actions]
                weak = "lock"
                lost = "lock"
                "#,
            ))
            .unwrap();
            assert!(config.validate().is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn destructive_needs_delay() {
        let config = Config::parse(
            r#"
            device = "AA:BB:CC:DD:EE:FF"
            grace_s = 5
            [actions]
            weak = "lock"
            lost = "poweroff"
            "#,
        )
        .unwrap();
        assert!(config.validate().is_err());
    }
}
