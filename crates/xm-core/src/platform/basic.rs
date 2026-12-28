//! Foundation sensors; discovery and all reads pass through the replaceable Source.
use crate::{
    model::{Device, Group, Kind, Sensor, SensorTree, Source as Provenance, Value},
    sampler::Backend,
    source::{self, Request, Source},
    units::{Quantity, Unit},
};
use std::sync::Arc;
pub struct Basic {
    source: Arc<dyn Source>,
    gpu: super::linux::GpuProbe,
}
impl Basic {
    pub fn new(source: Arc<dyn Source>) -> Self {
        Self {
            gpu: super::linux::GpuProbe::new(source.clone()),
            source,
        }
    }
}
fn sensor(
    source: &dyn Source,
    path: &str,
    id: String,
    label: String,
    kind: Kind,
    unit: Unit,
) -> Sensor {
    let origin = Provenance::new("sysfs", path);
    let value = match source::file(source, path) {
        Ok(v) => v
            .parse::<f64>()
            .ok()
            .and_then(|v| Quantity::new(v, unit))
            .map(|v| Value::known(v, origin.clone()))
            .unwrap_or_else(|| {
                Value::missing(crate::model::Missing::Failed(
                    "invalid sensor number".into(),
                ))
            }),
        Err(e) => Value::missing(e),
    };
    Sensor::new(id, label, kind, value, unit, origin)
}
impl Backend for Basic {
    fn sample(&mut self) -> Result<SensorTree, String> {
        let s = self.source.as_ref();
        let mut tree = SensorTree::default();
        if s.platform() == super::Platform::Linux {
            for name in source::list(s, "/sys/class/hwmon") {
                let root = format!("/sys/class/hwmon/{name}");
                let chip = source::file(s, &format!("{root}/name")).unwrap_or(name);
                let stable = source::text(s, Request::Canonicalize(format!("{root}/device")))
                    .unwrap_or_else(|_| root.clone());
                let id = format!("hwmon:{chip}:{stable}");
                let mut device = Device {
                    id: id.clone(),
                    label: chip,
                    groups: vec![],
                };
                for file in source::list(s, &root) {
                    let Some(channel) = file.strip_suffix("_input") else {
                        continue;
                    };
                    let (kind, unit) = if channel.starts_with("temp") {
                        (Kind::Temperature, Unit::Millidegrees)
                    } else if channel.starts_with("fan") {
                        (Kind::Fan, Unit::Rpm)
                    } else if channel.starts_with("in") {
                        (Kind::Voltage, Unit::Millivolts)
                    } else {
                        continue;
                    };
                    let label = source::file(s, &format!("{root}/{channel}_label"))
                        .unwrap_or(channel.into());
                    let reading = sensor(
                        s,
                        &format!("{root}/{file}"),
                        format!("{id}/{channel}"),
                        label,
                        kind,
                        unit,
                    );
                    if let Some(group) = device.groups.iter_mut().find(|g| g.kind == kind) {
                        group.sensors.push(reading);
                    } else {
                        device.groups.push(Group {
                            kind,
                            sensors: vec![reading],
                        });
                    }
                }
                tree.devices.push(device);
            }
        }
        if s.platform() == super::Platform::Linux
            && let Ok(readings) = self.gpu.sample()
        {
            for r in readings {
                let id = format!("gpu:{}", r.key);
                let mut device = Device {
                    id: id.clone(),
                    label: r.gpu.name,
                    groups: vec![],
                };
                for (field, label, kind, unit, value, scale) in [
                    (
                        "temperature",
                        "GPU temperature",
                        Kind::Temperature,
                        Unit::Millidegrees,
                        r.gpu.temperature_c,
                        1000.0,
                    ),
                    (
                        "power",
                        "GPU power",
                        Kind::Power,
                        Unit::Milliwatts,
                        r.gpu.power_w,
                        1000.0,
                    ),
                    (
                        "clock",
                        "GPU clock",
                        Kind::Clock,
                        Unit::Hertz,
                        r.gpu.clock_mhz.map(|v| v as f64),
                        1e6,
                    ),
                    (
                        "load",
                        "GPU utilization",
                        Kind::Load,
                        Unit::Percent,
                        r.gpu.utilization.map(|v| v as f64),
                        1.0,
                    ),
                    (
                        "memory_used",
                        "GPU memory used",
                        Kind::Data,
                        Unit::Bytes,
                        r.gpu.memory_used.map(|v| v as f64),
                        1.0,
                    ),
                ] {
                    let origin = Provenance::new("DRM/NVML", format!("{}:{field}", r.key));
                    let value = value
                        .and_then(|v| Quantity::new(v * scale, unit))
                        .map(|v| Value::known(v, origin.clone()))
                        .unwrap_or_default();
                    device.groups.push(Group {
                        kind,
                        sensors: vec![Sensor::new(
                            format!("{id}/{field}"),
                            label,
                            kind,
                            value,
                            unit,
                            origin,
                        )],
                    });
                }
                tree.devices.push(device);
            }
        }
        if s.platform() == super::Platform::Macos {
            let request = Request::IoRegistry {
                class: "IOHID".into(),
                property: "cpu_temperature".into(),
            };
            let (value, origin) = match s.read(&request) {
                Ok(b) => match serde_json::from_slice::<(f64, String)>(&b) {
                    Ok((celsius, path)) => {
                        let origin = Provenance::new("native", path);
                        let value = Quantity::new(celsius * 1000.0, Unit::Millidegrees)
                            .map(|v| Value::known(v, origin.clone()))
                            .unwrap_or_else(|| {
                                Value::missing(crate::model::Missing::Failed(
                                    "invalid temperature".into(),
                                ))
                            });
                        (value, origin)
                    }
                    Err(e) => (
                        Value::missing(crate::model::Missing::Failed(e.to_string())),
                        Provenance::new("native", "IOHID/SMC CPU temperature"),
                    ),
                },
                Err(e) => (
                    Value::missing(e),
                    Provenance::new("native", "IOHID/SMC CPU temperature"),
                ),
            };
            tree.devices.push(Device {
                id: "cpu".into(),
                label: "CPU".into(),
                groups: vec![Group {
                    kind: Kind::Temperature,
                    sensors: vec![Sensor::new(
                        "macos:cpu/temperature",
                        "CPU temperature",
                        Kind::Temperature,
                        value,
                        Unit::Millidegrees,
                        origin,
                    )],
                }],
            });
            let request = Request::IoRegistry {
                class: "IOAccelerator".into(),
                property: "PerformanceStatistics".into(),
            };
            if let Ok(b) = s.read(&request)
                && let Ok(gpu) = serde_json::from_slice::<crate::model::Gpu>(&b)
            {
                let origin = Provenance::new(
                    "IORegistry",
                    "IOAccelerator PerformanceStatistics:Device Utilization %",
                );
                let value = gpu
                    .utilization
                    .map(|v| {
                        Value::known(
                            Quantity {
                                raw: v as f64,
                                unit: Unit::Percent,
                            },
                            origin.clone(),
                        )
                    })
                    .unwrap_or_default();
                tree.devices.push(Device {
                    id: "gpu".into(),
                    label: gpu.name,
                    groups: vec![Group {
                        kind: Kind::Load,
                        sensors: vec![Sensor::new(
                            "ioreg:gpu/load",
                            "GPU utilization",
                            Kind::Load,
                            value,
                            Unit::Percent,
                            origin,
                        )],
                    }],
                });
            }
            let request = Request::IoRegistry {
                class: "AppleSmartBattery".into(),
                property: "summary".into(),
            };
            if let Ok(b) = s.read(&request)
                && let Ok((percent, status)) = serde_json::from_slice::<(u64, String)>(&b)
            {
                let origin = Provenance::new(
                    "IOPowerSources",
                    "InternalBattery Current Capacity / Max Capacity",
                );
                tree.devices.push(Device {
                    id: "battery".into(),
                    label: status,
                    groups: vec![Group {
                        kind: Kind::Level,
                        sensors: vec![Sensor::new(
                            "iops:battery/charge",
                            "Battery charge",
                            Kind::Level,
                            Value::known(
                                Quantity {
                                    raw: percent as f64,
                                    unit: Unit::Percent,
                                },
                                origin.clone(),
                            ),
                            Unit::Percent,
                            origin,
                        )],
                    }],
                });
            }
        }
        Ok(tree)
    }
}
