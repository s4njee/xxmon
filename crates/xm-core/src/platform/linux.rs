//! Read-only Linux GPU adapters using DRM sysfs. No subprocesses or privileged helpers.
//!
//! amdgpu exposes utilization, VRAM, temperature, power and clocks directly. i915/xe
//! expose clocks and power, but utilization needs the perf PMU, which usually needs
//! elevated privileges, so it is reported as unavailable rather than guessed.
use crate::model::Gpu;
use crate::source::{Live, Request, Source};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const DRM: &str = "/sys/class/drm";

/// A GPU reading plus a stable key (PCI slot) for history bookkeeping.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reading {
    pub key: String,
    pub gpu: Gpu,
}

struct Device {
    key: String,
    name: String,
    driver: String,
    card: PathBuf,
    device: PathBuf,
    hwmon: Option<PathBuf>,
    source: Arc<dyn Source>,
}

pub struct GpuProbe {
    devices: Vec<Device>,
    scanned: bool,
    source: Arc<dyn Source>,
}

impl Default for GpuProbe {
    fn default() -> Self {
        Self::new(Arc::new(Live))
    }
}
impl GpuProbe {
    pub fn new(source: Arc<dyn Source>) -> Self {
        Self {
            devices: vec![],
            scanned: false,
            source,
        }
    }
    pub fn sample(&mut self) -> Result<Vec<Reading>, String> {
        if !self.scanned {
            self.devices = discover(Path::new(DRM), self.source.clone());
            self.scanned = true;
        }
        let mut readings: Vec<Reading> = self
            .devices
            .iter_mut()
            .map(|device| {
                let mut reading = read(device);
                if reading.gpu.utilization.is_none()
                    && matches!(device.driver.as_str(), "i915" | "xe")
                {
                    let utilization = self
                        .source
                        .read(&Request::Perf(device.key.clone()))
                        .ok()
                        .and_then(|b| serde_json::from_slice::<Option<f64>>(&b).ok())
                        .flatten();
                    if let Some(v) = utilization {
                        reading.gpu.utilization = Some(v.round() as u64);
                        reading.gpu.status = "i915 perf PMU engine busy".into();
                    }
                }
                reading
            })
            .collect();
        if let Ok(bytes) = self.source.read(&Request::Nvml("sensors".into())) {
            for reading in serde_json::from_slice::<Vec<Reading>>(&bytes).unwrap_or_default() {
                if let Some(i) = readings.iter().position(|r| r.key == reading.key) {
                    readings[i] = reading;
                } else {
                    readings.push(reading);
                }
            }
        }
        if readings.is_empty() {
            return Err("No DRM GPU or NVML device found".into());
        }
        // Discrete cards (largest VRAM) first: that is usually the interesting one.
        readings.sort_by_key(|r| std::cmp::Reverse(r.gpu.memory_total.unwrap_or(0)));
        Ok(readings)
    }
}

fn discover(root: &Path, source: Arc<dyn Source>) -> Vec<Device> {
    let mut cards: Vec<PathBuf> = crate::source::list(source.as_ref(), &root.to_string_lossy())
        .into_iter()
        .filter(|n| {
            n.strip_prefix("card")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|n| root.join(n))
        .collect();
    cards.sort();
    let ids = PciIds::load(source.as_ref());
    let mut seen = std::collections::HashSet::new();
    cards
        .into_iter()
        .filter_map(|card| {
            let device = card.join("device");
            let real = PathBuf::from(
                crate::source::text(
                    source.as_ref(),
                    Request::Canonicalize(device.to_string_lossy().into()),
                )
                .ok()?,
            );
            let key = real.file_name()?.to_string_lossy().into_owned();
            if !seen.insert(key.clone()) {
                return None;
            }
            let driver = crate::source::text(
                source.as_ref(),
                Request::ReadLink(device.join("driver").to_string_lossy().into()),
            )
            .ok()
            .and_then(|p| {
                Path::new(&p)
                    .file_name()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
            let vendor = read_hex(source.as_ref(), &device.join("vendor"));
            let product = read_hex(source.as_ref(), &device.join("device"));
            let hwmon =
                crate::source::list(source.as_ref(), &device.join("hwmon").to_string_lossy())
                    .first()
                    .map(|n| device.join("hwmon").join(n));
            let name = read_trimmed(source.as_ref(), &device.join("product_name"))
                .filter(|n| !n.is_empty())
                .or_else(|| ids.name(vendor?, product?))
                .unwrap_or_else(|| {
                    format!(
                        "{} {}",
                        vendor.map_or("GPU", vendor_name),
                        card.file_name().unwrap_or_default().to_string_lossy()
                    )
                });
            Some(Device {
                key,
                name: crate::model::safe_text(&name),
                driver,
                card,
                device,
                hwmon,
                source: source.clone(),
            })
        })
        .collect()
}

fn read(device: &Device) -> Reading {
    let source = device.source.as_ref();
    let mut gpu = Gpu {
        name: device.name.clone(),
        ..Default::default()
    };
    // Reading most attributes resumes a runtime-suspended GPU, which costs
    // power on laptops. A suspended GPU is idle by definition.
    if read_trimmed(source, &device.device.join("power/runtime_status")).as_deref()
        == Some("suspended")
    {
        gpu.utilization = Some(0);
        gpu.status = format!("{} · runtime suspended", device.driver);
        return Reading {
            key: device.key.clone(),
            gpu,
        };
    }
    let hwmon = device.hwmon.as_deref();
    gpu.temperature_c = hwmon
        .and_then(|h| read_u64(source, &h.join("temp1_input")))
        .map(|v| v as f64 / 1000.0);
    gpu.power_w = hwmon
        .and_then(|h| {
            read_u64(source, &h.join("power1_average"))
                .or_else(|| read_u64(source, &h.join("power1_input")))
        })
        .map(|v| v as f64 / 1_000_000.0);
    match device.driver.as_str() {
        "amdgpu" | "radeon" => {
            gpu.utilization =
                read_u64(source, &device.device.join("gpu_busy_percent")).filter(|v| *v <= 100);
            gpu.memory_used = read_u64(source, &device.device.join("mem_info_vram_used"));
            gpu.memory_total = read_u64(source, &device.device.join("mem_info_vram_total"));
            gpu.clock_mhz = hwmon
                .and_then(|h| read_u64(source, &h.join("freq1_input")))
                .map(|hz| hz / 1_000_000);
            gpu.status = if gpu.utilization.is_some() {
                format!("{} · gpu_busy_percent", device.driver)
            } else {
                format!("{}: gpu_busy_percent unavailable", device.driver)
            };
        }
        "i915" | "xe" => {
            gpu.clock_mhz = read_u64(source, &device.card.join("gt_act_freq_mhz"))
                .or_else(|| read_u64(source, &device.device.join("tile0/gt0/freq0/act_freq")));
            gpu.status = format!(
                "{}: no readable perf PMU or DRM client counters access",
                device.driver
            );
        }
        "nvidia" => gpu.status = "nvidia: NVML support not implemented yet".into(),
        "" => gpu.status = "no kernel driver bound".into(),
        other => gpu.status = format!("{other}: utilization not exposed"),
    }
    Reading {
        key: device.key.clone(),
        gpu,
    }
}

fn read_trimmed(source: &dyn Source, path: &Path) -> Option<String> {
    crate::source::file(source, &path.to_string_lossy()).ok()
}

fn read_u64(source: &dyn Source, path: &Path) -> Option<u64> {
    read_trimmed(source, path)?.parse().ok()
}

fn read_hex(source: &dyn Source, path: &Path) -> Option<u16> {
    u16::from_str_radix(read_trimmed(source, path)?.trim_start_matches("0x"), 16).ok()
}

fn vendor_name(vendor: u16) -> &'static str {
    match vendor {
        0x1002 => "AMD",
        0x10de => "NVIDIA",
        0x8086 => "Intel",
        0x106b => "Apple",
        _ => "GPU",
    }
}

/// Minimal reader for the system PCI ID database, read once at discovery.
struct PciIds(Option<String>);

impl PciIds {
    fn load(source: &dyn Source) -> Self {
        Self(
            [
                "/usr/share/hwdata/pci.ids",
                "/usr/share/misc/pci.ids",
                "/usr/share/pci.ids",
            ]
            .iter()
            .find_map(|p| crate::source::file(source, p).ok()),
        )
    }

    fn name(&self, vendor: u16, device: u16) -> Option<String> {
        lookup(self.0.as_deref()?, vendor, device)
    }
}

/// Prefers the marketing name in brackets, e.g. `Navi 48 [Radeon RX 9070]` → `Radeon RX 9070`.
pub fn lookup(db: &str, vendor: u16, device: u16) -> Option<String> {
    let vendor_tag = format!("{vendor:04x}  ");
    let device_tag = format!("\t{device:04x}  ");
    let mut in_vendor = false;
    for line in db.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with('\t') {
            if in_vendor {
                return None;
            }
            in_vendor = line.starts_with(&vendor_tag);
        } else if in_vendor && let Some(name) = line.strip_prefix(&device_tag) {
            let name = name.trim();
            let short = name
                .rfind('[')
                .and_then(|start| name[start + 1..].strip_suffix(']'))
                .filter(|s| !s.is_empty())
                .unwrap_or(name);
            let vendor = vendor_name(vendor);
            return Some(if short.contains(vendor) || vendor == "GPU" {
                short.to_owned()
            } else {
                format!("{vendor} {short}")
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    struct TestFiles;
    impl Source for TestFiles {
        fn read(&self, r: &Request) -> Result<Vec<u8>, crate::model::Missing> {
            let out = match r {
                Request::File(p) => fs::read(p),
                Request::ListDir(p) => fs::read_dir(p).map(|es| {
                    serde_json::to_vec(
                        &es.flatten()
                            .map(|e| e.file_name().to_string_lossy().into_owned())
                            .collect::<Vec<_>>(),
                    )
                    .unwrap()
                }),
                Request::Canonicalize(p) => {
                    fs::canonicalize(p).map(|p| p.to_string_lossy().as_bytes().to_vec())
                }
                Request::ReadLink(p) => {
                    fs::read_link(p).map(|p| p.to_string_lossy().as_bytes().to_vec())
                }
                _ => return Err(crate::model::Missing::Unsupported),
            };
            out.map_err(|e| crate::model::Missing::Failed(e.to_string()))
        }
    }

    const DB: &str = "# comment\n1002  Advanced Micro Devices, Inc. [AMD/ATI]\n\t164e  Raphael\n\t7550  Navi 48 [Radeon RX 9070/9070 XT/9070 GRE]\n\t\t1002 0001  Sub\n10de  NVIDIA Corporation\n\t2684  AD102 [GeForce RTX 4090]\n";

    #[test]
    fn pci_ids_prefer_marketing_names() {
        assert_eq!(
            lookup(DB, 0x1002, 0x7550).as_deref(),
            Some("AMD Radeon RX 9070/9070 XT/9070 GRE")
        );
        assert_eq!(lookup(DB, 0x1002, 0x164e).as_deref(), Some("AMD Raphael"));
        assert_eq!(
            lookup(DB, 0x10de, 0x2684).as_deref(),
            Some("NVIDIA GeForce RTX 4090")
        );
        assert_eq!(lookup(DB, 0x10de, 0x7550), None);
    }

    #[test]
    fn fake_amdgpu_sysfs_tree_is_read() {
        let root = std::env::temp_dir().join(format!("xtop-drm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let pci = root.join("pci/0000:03:00.0");
        let hwmon = pci.join("hwmon/hwmon3");
        fs::create_dir_all(&hwmon).unwrap();
        fs::create_dir_all(root.join("drivers/amdgpu")).unwrap();
        fs::create_dir_all(root.join("drm/card1")).unwrap();
        std::os::unix::fs::symlink(&pci, root.join("drm/card1/device")).unwrap();
        std::os::unix::fs::symlink(root.join("drivers/amdgpu"), pci.join("driver")).unwrap();
        // A connector directory must not be mistaken for a card.
        fs::create_dir_all(root.join("drm/card1-DP-1")).unwrap();
        for (file, value) in [
            ("vendor", "0x1002"),
            ("device", "0x7550"),
            ("product_name", "Test Radeon"),
            ("gpu_busy_percent", "42"),
            ("mem_info_vram_used", "1073741824"),
            ("mem_info_vram_total", "17179869184"),
        ] {
            fs::write(pci.join(file), value).unwrap();
        }
        for (file, value) in [
            ("temp1_input", "58000"),
            ("power1_average", "35000000"),
            ("freq1_input", "1429000000"),
        ] {
            fs::write(hwmon.join(file), value).unwrap();
        }
        let devices = discover(&root.join("drm"), Arc::new(TestFiles));
        assert_eq!(devices.len(), 1);
        let reading = read(&devices[0]);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(reading.key, "0000:03:00.0");
        assert_eq!(reading.gpu.name, "Test Radeon");
        assert_eq!(reading.gpu.utilization, Some(42));
        assert_eq!(reading.gpu.memory_used, Some(1 << 30));
        assert_eq!(reading.gpu.memory_total, Some(16 << 30));
        assert_eq!(reading.gpu.temperature_c, Some(58.0));
        assert_eq!(reading.gpu.power_w, Some(35.0));
        assert_eq!(reading.gpu.clock_mhz, Some(1429));
    }
}
