//! Shared Linux hardware summary readers (xtop compatibility units: MHz and Celsius).
use crate::source::{self, Source};
use std::path::Path;
fn number(source: &dyn Source, path: impl AsRef<Path>) -> Option<u64> {
    source::file(source, &path.as_ref().to_string_lossy())
        .ok()?
        .trim()
        .parse()
        .ok()
}
pub fn frequency(source: &dyn Source) -> Option<u64> {
    let values: Vec<_> = source::list(source, "/sys/devices/system/cpu/cpufreq")
        .into_iter()
        .filter_map(|name| {
            let root = Path::new("/sys/devices/system/cpu/cpufreq").join(name);
            number(source, root.join("scaling_cur_freq"))
                .or_else(|| number(source, root.join("cpuinfo_cur_freq")))
        })
        .collect();
    if !values.is_empty() {
        return Some(values.iter().sum::<u64>() / values.len() as u64 / 1000);
    }
    let text = source::file(source, "/proc/cpuinfo").ok()?;
    let values: Vec<f64> = text
        .lines()
        .filter_map(|l| {
            l.strip_prefix("cpu MHz")?
                .split_once(':')?
                .1
                .trim()
                .parse()
                .ok()
        })
        .collect();
    (!values.is_empty()).then(|| (values.iter().sum::<f64>() / values.len() as f64).round() as u64)
}
pub fn temperature(source: &dyn Source) -> Option<f64> {
    let mut temperatures = Vec::new();
    for dir in source::list(source, "/sys/class/hwmon") {
        let root = Path::new("/sys/class/hwmon").join(dir);
        let name = source::file(source, &root.join("name").to_string_lossy()).unwrap_or_default();
        if !matches!(
            name.trim(),
            "k10temp" | "coretemp" | "zenpower" | "cpu_thermal"
        ) {
            continue;
        }
        for file in source::list(source, &root.to_string_lossy()) {
            if file.starts_with("temp")
                && file.ends_with("_input")
                && let Some(v) = number(source, root.join(file)).filter(|v| *v < 150000)
            {
                temperatures.push(v);
            }
        }
    }
    temperatures.into_iter().max().map(|v| v as f64 / 1000.0)
}
pub fn battery(source: &dyn Source) -> Option<(u64, String)> {
    let mut percentages = Vec::new();
    let mut status = String::new();
    for name in source::list(source, "/sys/class/power_supply") {
        let p = Path::new("/sys/class/power_supply").join(name);
        if source::file(source, &p.join("type").to_string_lossy())
            .ok()
            .as_deref()
            != Some("Battery")
        {
            continue;
        }
        let pair = number(source, p.join("energy_now"))
            .zip(number(source, p.join("energy_full")))
            .or_else(|| {
                number(source, p.join("charge_now")).zip(number(source, p.join("charge_full")))
            })
            .or_else(|| number(source, p.join("capacity")).map(|v| (v, 100)));
        if let Some((n, f)) = pair
            && f > 0
        {
            percentages.push(n.saturating_mul(100).checked_div(f).unwrap_or(0).min(100));
        }
        let s = source::file(source, &p.join("status").to_string_lossy()).unwrap_or_default();
        if status.is_empty() || s.trim() == "Discharging" {
            status = s.trim().into();
        }
    }
    (!percentages.is_empty()).then(|| {
        (
            percentages.iter().sum::<u64>() / percentages.len() as u64,
            status,
        )
    })
}

/// Intel macOS nominal frequency, in the MHz unit used by xtop's header.
pub fn nominal_frequency(source: &dyn Source) -> Option<u64> {
    source::unsigned(source, source::Request::Sysctl("hw.cpufrequency".into()))
        .ok()
        .map(|hz| hz / 1_000_000)
}
