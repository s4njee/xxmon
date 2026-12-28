//! Shared DRM fdinfo decoding and counter math; process enumeration stays in xtop.
use crate::sampler::CounterRate;
use std::{collections::HashMap, time::Duration};
#[derive(Default)]
pub struct DrmRate {
    rate: CounterRate,
    high: u64,
}
impl DrmRate {
    fn update(&mut self, now: Duration, counter: u64, gap: Duration) -> Option<f64> {
        // DRM permits temporary decreases; keep the previous high value until
        // the driver catches up rather than treating the rebound as new work.
        self.high = self.high.max(counter);
        self.rate.update(now, Some(self.high), gap)
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Engine {
    pub counter: u64,
    pub capacity: u64,
    pub ns: bool,
    pub total: Option<u64>,
    pub frequency: Option<u64>,
}
#[derive(Default, Debug)]
pub struct Client {
    pub device: String,
    pub id: String,
    pub engines: HashMap<String, Engine>,
    pub memory: Option<u64>,
}
pub fn parse(text: &str) -> Option<Client> {
    let mut c = Client::default();
    let mut capacities: HashMap<String, u64> = HashMap::new();
    let mut cycles = HashMap::new();
    let mut totals = HashMap::new();
    let mut frequencies = HashMap::new();
    let mut memory: HashMap<String, (u8, u64)> = HashMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if key == "drm-pdev" {
            c.device = value.into();
            continue;
        }
        if key == "drm-client-id" {
            c.id = value.into();
            continue;
        }
        let mut fields = value.split_whitespace();
        let Some(v) = fields.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let unit = fields.next();
        if let Some(name) = key.strip_prefix("drm-engine-capacity-") {
            if v > 0 {
                capacities.insert(name.into(), v);
            }
            continue;
        }
        if let Some(name) = key.strip_prefix("drm-engine-") {
            if unit == Some("ns") {
                c.engines.insert(
                    name.into(),
                    Engine {
                        counter: v,
                        ns: true,
                        capacity: 1,
                        ..Default::default()
                    },
                );
            }
            continue;
        }
        if let Some(name) = key.strip_prefix("drm-cycles-") {
            cycles.insert(name.to_owned(), v);
            continue;
        }
        if let Some(name) = key.strip_prefix("drm-total-cycles-") {
            totals.insert(name.to_owned(), v);
            continue;
        }
        if let Some(name) = key.strip_prefix("drm-maxfreq-") {
            let factor = match unit {
                None | Some("Hz") => 1,
                Some("KHz") | Some("kHz") => 1000,
                Some("MHz") => 1_000_000,
                _ => continue,
            };
            if let Some(v) = v.checked_mul(factor) {
                frequencies.insert(name.to_owned(), v);
            }
            continue;
        }
        let region = key
            .strip_prefix("drm-resident-")
            .map(|r| (r, 3))
            .or_else(|| key.strip_prefix("drm-memory-").map(|r| (r, 2)))
            .or_else(|| key.strip_prefix("drm-total-").map(|r| (r, 1)));
        if let Some((region, rank)) = region {
            let factor = match unit {
                None | Some("B") => 1,
                Some("KiB") => 1024,
                Some("MiB") => 1048576,
                _ => continue,
            };
            let entry = memory.entry(region.into()).or_default();
            if rank > entry.0 {
                *entry = (rank, v.saturating_mul(factor));
            }
        }
    }
    for (name, counter) in cycles {
        if totals.contains_key(&name) || frequencies.contains_key(&name) {
            c.engines.entry(name.clone()).or_insert(Engine {
                counter,
                ns: false,
                capacity: 1,
                total: totals.get(&name).copied(),
                frequency: frequencies.get(&name).copied(),
            });
        }
    }
    for (name, engine) in &mut c.engines {
        engine.capacity = capacities.get(name).copied().unwrap_or(1);
    }
    c.memory = (!memory.is_empty()).then(|| {
        memory
            .values()
            .fold(0u64, |sum, (_, v)| sum.saturating_add(*v))
    });
    (!c.id.is_empty()).then_some(c)
}
pub fn observe(
    rates: &mut HashMap<String, DrmRate>,
    key: &str,
    e: Engine,
    now: Duration,
    gap: Duration,
) -> Option<f64> {
    let rate = rates
        .entry(key.into())
        .or_default()
        .update(now, e.counter, gap);
    if e.ns {
        return rate.map(|v| v / 1e9 * 100.0);
    }
    let clock = e
        .total
        .and_then(|v| {
            rates
                .entry(format!("{key}:clock"))
                .or_default()
                .update(now, v, gap)
        })
        .or(e.frequency.map(|v| v as f64));
    rate.zip(clock)
        .filter(|(_, clock)| *clock > 0.0)
        .map(|(busy, clock)| busy / clock * 100.0)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fdinfo_units_capacity_memory_aliases_and_non_pci_clients() {
        let c=parse("drm-pdev: 0000:01:00.0\ndrm-client-id: 42\ndrm-engine-render: 123 ns\ndrm-engine-capacity-render: 2\ndrm-memory-vram: 10 KiB\ndrm-resident-vram: 10 KiB\ndrm-total-vram: 20 KiB\ndrm-memory-gtt: 2 KiB").unwrap();
        assert_eq!(c.engines["render"].counter, 123);
        assert_eq!(c.engines["render"].capacity, 2);
        assert_eq!(c.memory, Some(12 * 1024));
        assert!(
            parse("drm-client-id: 9\ndrm-cycles-gr: 123\ndrm-maxfreq-gr: 100 MHz")
                .unwrap()
                .engines
                .contains_key("gr")
        );
        assert!(parse("drm-driver: i915").is_none());
    }
    #[test]
    fn cycle_ratios_and_counter_regressions_cannot_generate_rebound_spikes() {
        let mut rates = HashMap::new();
        let gap = Duration::from_secs(3);
        let e = Engine {
            counter: 100,
            total: Some(1000),
            capacity: 1,
            ..Default::default()
        };
        assert!(observe(&mut rates, "a", e, Duration::ZERO, gap).is_none());
        let e = Engine {
            counter: 150,
            total: Some(1100),
            ..e
        };
        assert_eq!(
            observe(&mut rates, "a", e, Duration::from_secs(1), gap),
            Some(50.0)
        );
        let e = Engine {
            counter: 120,
            total: Some(1200),
            ..e
        };
        assert_eq!(
            observe(&mut rates, "a", e, Duration::from_secs(2), gap),
            Some(0.0)
        );
        let e = Engine {
            counter: 160,
            total: Some(1300),
            ..e
        };
        assert_eq!(
            observe(&mut rates, "a", e, Duration::from_secs(3), gap),
            Some(10.0)
        );
    }
}
