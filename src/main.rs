mod action;
mod config;
mod hci;
mod machine;
mod status;

use anyhow::{anyhow, Context, Result};
use config::{Config, Tuning};
use machine::{Effect, Event, Machine, Thresholds, Trigger};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::signal::unix::{signal, SignalKind};

const HCI_FAIL_LIMIT: Duration = Duration::from_secs(60);
const DESTRUCTIVE_COOLDOWN_FLOOR_S: f64 = 60.0;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let config = Config::load(std::env::args().nth(1).map(Into::into))?;
    let t = config.tuning.clone();
    let cooldown = |action: &config::Action| {
        let floor = if action.destructive() {
            DESTRUCTIVE_COOLDOWN_FLOOR_S
        } else {
            0.0
        };
        Tuning::secs(t.cooldown_s.max(floor))
    };
    let th = Thresholds {
        rssi_low: t.rssi_low,
        rssi_high: t.rssi_high,
        hold: Tuning::secs(t.hold_s),
        warn: Tuning::secs(t.warn_s),
        grace: Tuning::secs(t.grace_s),
        cooldown_weak: cooldown(&config.actions.weak),
        cooldown_lost: cooldown(&config.actions.lost),
    };
    let retry = Tuning::secs(t.retry_s);

    let session = bluer::Session::new().await?;
    let adapter = session.adapter(&config.adapter)?;
    let dev_id: u16 = config
        .adapter
        .trim_start_matches(|c: char| !c.is_ascii_digit())
        .parse()
        .with_context(|| format!("no adapter index in {:?}", config.adapter))?;
    let address: bluer::Address = config.device.parse().map_err(|e| anyhow!("{e}"))?;
    let device = adapter.device(address)?;
    let hci = hci::Hci::open(dev_id, &config.device, t.require_encryption)?;

    let mut state = Machine::Disarmed;
    let mut auto_arm = t.auto_arm;
    let mut ewma: Option<f64> = None;
    let mut last_attempt: Option<Instant> = None;
    let mut tick = tokio::time::interval(t.tick());
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut arm = signal(SignalKind::user_defined1())?;
    let mut disarm = signal(SignalKind::user_defined2())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hci_broken: Option<Instant> = None;
    let mut unencrypted = false;
    let status_path =
        std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("proximityd.json"));
    let status_every = Tuning::secs(t.status_s);
    let mut last_status = String::new();
    let mut last_publish: Option<Instant> = None;

    println!(
        "proximityd: {} on {}, {}{}",
        config.device,
        config.adapter,
        state.name(),
        if auto_arm { " (auto-arm pending)" } else { "" }
    );

    let outcome = loop {
        let event = tokio::select! {
            _ = tick.tick() => match hci.probe() {
                Ok(hci::Link::Rssi(raw)) => {
                    hci_broken = None;
                    unencrypted = false;
                    let sample = f64::from(raw);
                    let smoothed = ewma.map_or(sample, |e| t.alpha.mul_add(sample - e, e));
                    ewma = Some(smoothed);
                    Event::Rssi(smoothed)
                }
                Ok(hci::Link::Down) => {
                    hci_broken = None;
                    unencrypted = false;
                    ewma = None;
                    Event::Down
                }
                Ok(hci::Link::Unencrypted) => {
                    hci_broken = None;
                    if !unencrypted {
                        unencrypted = true;
                        eprintln!("link connected but unencrypted; treating as absent");
                    }
                    ewma = None;
                    Event::Down
                }
                Err(error) => {
                    let since = match hci_broken {
                        Some(at) => at,
                        None => {
                            let now = Instant::now();
                            hci_broken = Some(now);
                            eprintln!("hci: {error}; skipping samples until it recovers");
                            if let Some(path) = &status_path {
                                let current = status::render("error", None, &config.device);
                                if status::publish(path, &current).is_ok() {
                                    last_status = current;
                                    last_publish = None;
                                }
                            }
                            now
                        }
                    };
                    if since.elapsed() >= HCI_FAIL_LIMIT {
                        break Err(anyhow!(
                            "hci failing for {}s, exiting for restart",
                            HCI_FAIL_LIMIT.as_secs()
                        ));
                    }
                    continue;
                }
            },
            _ = arm.recv() => Event::Arm,
            _ = disarm.recv() => Event::Disarm,
            _ = terminate.recv() => break Ok(()),
            _ = interrupt.recv() => break Ok(()),
        };

        if matches!(event, Event::Down)
            && !unencrypted
            && last_attempt.is_none_or(|at| at.elapsed() >= retry)
        {
            last_attempt = Some(Instant::now());
            let adapter = adapter.clone();
            let device = device.clone();
            tokio::spawn(async move {
                if !adapter.is_powered().await.unwrap_or(true) {
                    return;
                }
                match tokio::time::timeout(retry, device.connect()).await {
                    Ok(Ok(())) | Err(_) => {}
                    Ok(Err(error)) => eprintln!("connect: {error}"),
                }
            });
        }

        if auto_arm {
            match event {
                Event::Rssi(x) if x > t.rssi_high => {
                    auto_arm = false;
                    (state, _) = state.step(Event::Arm, Instant::now(), &th);
                    println!("device seen: armed");
                }
                Event::Arm | Event::Disarm => auto_arm = false,
                _ => {}
            }
        }

        let (next, effect) = state.step(event, Instant::now(), &th);
        let transitioned = next.name() != state.name();
        if transitioned {
            match ewma {
                Some(x) => println!("{} → {} (rssi {x:.0})", state.name(), next.name()),
                None => println!("{} → {}", state.name(), next.name()),
            }
        }
        state = next;

        match effect {
            Some(Effect::Warn(trigger)) => {
                let (cause, window) = match trigger {
                    Trigger::Weak => ("weak signal", t.warn_s),
                    Trigger::Lost => ("link lost", t.grace_s),
                };
                println!("{cause}: firing in {window:.0}s unless it recovers");
                if let Some(warn) = &config.actions.warn {
                    action::run(warn);
                }
            }
            Some(Effect::Fire(trigger)) => action::run(match trigger {
                Trigger::Weak => &config.actions.weak,
                Trigger::Lost => &config.actions.lost,
            }),
            Some(Effect::Rearm) | None => {}
        }

        if let Some(path) = &status_path {
            let due = transitioned || last_publish.is_none_or(|at| at.elapsed() >= status_every);
            let current = status::render(state.name(), ewma, &config.device);
            if due && current != last_status {
                if let Err(error) = status::publish(path, &current) {
                    eprintln!("status: {error}");
                }
                last_status = current;
                last_publish = Some(Instant::now());
            }
        }
    };

    if let Some(path) = &status_path {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("tmp"));
    }
    outcome
}
