use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Weak,
    Lost,
}

#[derive(Debug, Clone, Copy)]
pub enum Event {
    Rssi(f64),
    Down,
    Arm,
    Disarm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Warn(Trigger),
    Fire(Trigger),
    Rearm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Machine {
    Disarmed,
    Near {
        below_since: Option<Instant>,
    },
    Weak {
        since: Instant,
    },
    Lost {
        since: Instant,
    },
    Fired {
        trigger: Trigger,
        recovered: Option<Instant>,
    },
}

pub struct Thresholds {
    pub rssi_low: f64,
    pub rssi_high: f64,
    pub hold: Duration,
    pub warn: Duration,
    pub grace: Duration,
    pub cooldown_weak: Duration,
    pub cooldown_lost: Duration,
}

impl Thresholds {
    fn cooldown(&self, trigger: Trigger) -> Duration {
        match trigger {
            Trigger::Weak => self.cooldown_weak,
            Trigger::Lost => self.cooldown_lost,
        }
    }
}

impl Machine {
    pub const ARMED: Self = Self::Near { below_since: None };

    pub fn name(self) -> &'static str {
        match self {
            Self::Disarmed => "disarmed",
            Self::Near { .. } => "near",
            Self::Weak { .. } => "weak",
            Self::Lost { .. } => "lost",
            Self::Fired { .. } => "fired",
        }
    }

    pub fn step(self, event: Event, now: Instant, th: &Thresholds) -> (Self, Option<Effect>) {
        use {Event as E, Machine as M};
        match (self, event) {
            (M::Disarmed, E::Arm) => (M::ARMED, None),
            (state, E::Arm) => (state, None),
            (_, E::Disarm) => (M::Disarmed, None),
            (M::Disarmed, _) => (M::Disarmed, None),

            (M::Near { .. }, E::Down) => {
                (M::Lost { since: now }, Some(Effect::Warn(Trigger::Lost)))
            }
            (M::Weak { .. }, E::Down) => (M::Lost { since: now }, None),

            (M::Near { below_since }, E::Rssi(x)) => {
                if x >= th.rssi_low {
                    return (M::ARMED, None);
                }
                let since = below_since.unwrap_or(now);
                if now.duration_since(since) >= th.hold {
                    (M::Weak { since: now }, Some(Effect::Warn(Trigger::Weak)))
                } else {
                    (
                        M::Near {
                            below_since: Some(since),
                        },
                        None,
                    )
                }
            }

            (M::Weak { since }, E::Rssi(x)) => {
                if x > th.rssi_high {
                    (M::ARMED, None)
                } else if now.duration_since(since) >= th.warn {
                    let trigger = Trigger::Weak;
                    (
                        M::Fired {
                            trigger,
                            recovered: None,
                        },
                        Some(Effect::Fire(trigger)),
                    )
                } else {
                    (M::Weak { since }, None)
                }
            }

            (M::Lost { .. }, E::Rssi(_)) => (M::ARMED, None),
            (M::Lost { since }, E::Down) => {
                if now.duration_since(since) >= th.grace {
                    let trigger = Trigger::Lost;
                    (
                        M::Fired {
                            trigger,
                            recovered: None,
                        },
                        Some(Effect::Fire(trigger)),
                    )
                } else {
                    (M::Lost { since }, None)
                }
            }

            (M::Fired { trigger, recovered }, E::Rssi(x)) => {
                if x <= th.rssi_high {
                    return (
                        M::Fired {
                            trigger,
                            recovered: None,
                        },
                        None,
                    );
                }
                let since = recovered.unwrap_or(now);
                if now.duration_since(since) >= th.cooldown(trigger) {
                    (M::ARMED, Some(Effect::Rearm))
                } else {
                    (
                        M::Fired {
                            trigger,
                            recovered: Some(since),
                        },
                        None,
                    )
                }
            }
            (M::Fired { trigger, .. }, E::Down) => (
                M::Fired {
                    trigger,
                    recovered: None,
                },
                None,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn th() -> Thresholds {
        Thresholds {
            rssi_low: -75.0,
            rssi_high: -65.0,
            hold: Duration::from_secs(5),
            warn: Duration::from_secs(10),
            grace: Duration::from_secs(15),
            cooldown_weak: Duration::from_secs(60),
            cooldown_lost: Duration::from_secs(60),
        }
    }

    fn run(start: Machine, steps: &[(u64, Event)]) -> (Machine, Vec<Effect>) {
        let base = Instant::now();
        let th = th();
        steps.iter().fold((start, vec![]), |(m, mut fx), &(s, ev)| {
            let (m, fx1) = m.step(ev, base + Duration::from_secs(s), &th);
            fx.extend(fx1);
            (m, fx)
        })
    }

    #[test]
    fn weak_path_warns_then_fires() {
        let (m, fx) = run(
            Machine::ARMED,
            &[
                (0, Event::Rssi(-80.0)),
                (5, Event::Rssi(-80.0)),
                (14, Event::Rssi(-80.0)),
                (15, Event::Rssi(-80.0)),
            ],
        );
        assert_eq!(m.name(), "fired");
        assert_eq!(
            fx,
            vec![Effect::Warn(Trigger::Weak), Effect::Fire(Trigger::Weak)]
        );
    }

    #[test]
    fn recovery_cancels_warning() {
        let (m, fx) = run(
            Machine::ARMED,
            &[
                (0, Event::Rssi(-80.0)),
                (5, Event::Rssi(-80.0)),
                (6, Event::Rssi(-60.0)),
            ],
        );
        assert_eq!(m, Machine::ARMED);
        assert_eq!(fx, vec![Effect::Warn(Trigger::Weak)]);
    }

    #[test]
    fn hold_requires_continuity() {
        let (m, fx) = run(
            Machine::ARMED,
            &[
                (0, Event::Rssi(-80.0)),
                (4, Event::Rssi(-70.0)),
                (8, Event::Rssi(-80.0)),
            ],
        );
        assert_eq!(m.name(), "near");
        assert!(fx.is_empty());
    }

    #[test]
    fn lost_warns_then_fires_after_grace() {
        let (m, fx) = run(
            Machine::ARMED,
            &[(0, Event::Down), (14, Event::Down), (15, Event::Down)],
        );
        assert_eq!(m.name(), "fired");
        assert_eq!(
            fx,
            vec![Effect::Warn(Trigger::Lost), Effect::Fire(Trigger::Lost)]
        );
    }

    #[test]
    fn reconnect_within_grace_recovers() {
        let (m, fx) = run(
            Machine::ARMED,
            &[(0, Event::Down), (10, Event::Rssi(-50.0))],
        );
        assert_eq!(m, Machine::ARMED);
        assert_eq!(fx, vec![Effect::Warn(Trigger::Lost)]);
    }

    #[test]
    fn escalation_from_weak_does_not_rewarn() {
        let (m, fx) = run(
            Machine::ARMED,
            &[
                (0, Event::Rssi(-80.0)),
                (5, Event::Rssi(-80.0)),
                (6, Event::Down),
            ],
        );
        assert_eq!(m.name(), "lost");
        assert_eq!(fx, vec![Effect::Warn(Trigger::Weak)]);
    }

    #[test]
    fn cooldown_is_per_trigger() {
        let mut th = th();
        th.cooldown_lost = Duration::from_secs(120);
        let base = Instant::now();
        let fired = Machine::Fired {
            trigger: Trigger::Lost,
            recovered: None,
        };
        let (m, _) = fired.step(Event::Rssi(-50.0), base, &th);
        let (m, fx) = m.step(Event::Rssi(-50.0), base + Duration::from_secs(60), &th);
        assert_eq!(m.name(), "fired");
        assert!(fx.is_none());
        let (m, fx) = m.step(Event::Rssi(-50.0), base + Duration::from_secs(120), &th);
        assert_eq!(m, Machine::ARMED);
        assert_eq!(fx, Some(Effect::Rearm));
    }

    #[test]
    fn cooldown_rearms_after_sustained_recovery() {
        let fired = Machine::Fired {
            trigger: Trigger::Weak,
            recovered: None,
        };
        let (m, fx) = run(fired, &[(0, Event::Rssi(-50.0)), (60, Event::Rssi(-50.0))]);
        assert_eq!(m, Machine::ARMED);
        assert_eq!(fx, vec![Effect::Rearm]);
    }

    #[test]
    fn relapse_resets_cooldown() {
        let fired = Machine::Fired {
            trigger: Trigger::Weak,
            recovered: None,
        };
        let (m, fx) = run(
            fired,
            &[
                (0, Event::Rssi(-50.0)),
                (30, Event::Rssi(-70.0)),
                (60, Event::Rssi(-50.0)),
            ],
        );
        assert_eq!(m.name(), "fired");
        assert!(fx.is_empty());
    }

    #[test]
    fn disarm_wins_everywhere() {
        for start in [
            Machine::ARMED,
            Machine::Lost {
                since: Instant::now(),
            },
        ] {
            let (m, fx) = run(start, &[(0, Event::Disarm), (100, Event::Down)]);
            assert_eq!(m, Machine::Disarmed);
            assert!(fx.is_empty());
        }
    }

    #[test]
    fn arm_from_disarmed_only() {
        let (m, _) = run(Machine::Disarmed, &[(0, Event::Arm)]);
        assert_eq!(m, Machine::ARMED);
        let lost = Machine::Lost {
            since: Instant::now(),
        };
        let (m, _) = run(lost, &[(0, Event::Arm)]);
        assert_eq!(m.name(), "lost");
    }
}
