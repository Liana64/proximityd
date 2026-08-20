use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub fn render(state: &str, ewma: Option<f64>, device: &str) -> String {
    let text = ewma.map_or_else(|| state.into(), |x| format!("{x:.0} dBm"));
    let percentage = ewma.map_or(0.0, |x| ((x + 90.0) / 0.6).clamp(0.0, 100.0)) as i64;
    let tooltip = ewma.map_or_else(
        || format!("{device} · {state}"),
        |x| format!("{device} · {state} · {x:.0} dBm"),
    );
    format!(
        r#"{{"text":"{text}","class":"{state}","percentage":{percentage},"tooltip":"{tooltip}"}}"#
    )
}

pub fn publish(path: &Path, status: &str) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?
        .write_all(status.as_bytes())?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connected_shows_rssi() {
        assert_eq!(
            render("near", Some(-62.4), "AA:BB:CC:DD:EE:FF"),
            r#"{"text":"-62 dBm","class":"near","percentage":46,"tooltip":"AA:BB:CC:DD:EE:FF · near · -62 dBm"}"#
        );
    }

    #[test]
    fn down_shows_state() {
        assert_eq!(
            render("lost", None, "AA:BB:CC:DD:EE:FF"),
            r#"{"text":"lost","class":"lost","percentage":0,"tooltip":"AA:BB:CC:DD:EE:FF · lost"}"#
        );
    }
}
