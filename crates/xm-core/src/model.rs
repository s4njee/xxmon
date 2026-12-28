//! Schema 1: missing data always carries a reason; known fields carry provenance.
use crate::units::{Bytes, Hertz, Quantity, Unit};
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub backend: String,
    pub path: String,
}
impl Source {
    pub fn new(backend: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            backend: backend.into(),
            path: path.into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unlock {
    pub command: String,
    pub reason: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", content = "detail", rename_all = "snake_case")]
pub enum Missing {
    Absent,
    Unsupported,
    NeedsPrivilege { how: Unlock },
    Failed(String),
}
impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Absent => write!(f, "not present"),
            Self::Unsupported => write!(f, "not supported yet"),
            Self::NeedsPrivilege { how } => write!(f, "{} ({})", how.reason, how.command),
            Self::Failed(error) => write!(f, "read failed: {error}"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Value<T> {
    Known { value: T, source: Source },
    Missing { missing: Missing },
}
impl<T> Default for Value<T> {
    fn default() -> Self {
        Self::missing(Missing::Unsupported)
    }
}
impl<T> Value<T> {
    pub fn known(value: T, source: Source) -> Self {
        Self::Known { value, source }
    }
    pub fn missing(missing: Missing) -> Self {
        Self::Missing { missing }
    }
    pub fn get(&self) -> Option<&T> {
        match self {
            Self::Known { value, .. } => Some(value),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuPackage {
    pub name: Value<String>,
    pub vendor: Value<String>,
    pub architecture: Value<String>,
    pub family: Value<u32>,
    pub model: Value<u32>,
    pub stepping: Value<u32>,
    pub codename: Value<String>,
    pub microcode: Value<String>,
    pub cores: Value<u32>,
    pub threads: Value<u32>,
    pub nominal_clock: Value<Hertz>,
    pub features: Value<Vec<String>>,
    pub caches: Vec<Cache>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cache {
    pub level: Value<u8>,
    pub kind: Value<String>,
    pub size: Value<Bytes>,
    pub line_bytes: Value<u32>,
    pub ways: Value<u32>,
    pub shared_cores: Value<u32>,
    pub instances: Value<u32>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Component {
    pub id: String,
    pub fields: std::collections::BTreeMap<String, Value<String>>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    pub total: Value<Bytes>,
    pub kind: Value<String>,
    pub configured_speed: Value<Hertz>,
    pub channels: Value<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Inventory {
    pub schema: u32,
    pub os: Component,
    pub cpus: Vec<CpuPackage>,
    pub board: Component,
    pub firmware: Component,
    pub memory: Memory,
    pub modules: Vec<Component>,
    pub gpus: Vec<Component>,
    pub drives: Vec<Component>,
    pub batteries: Vec<Component>,
    pub displays: Vec<Component>,
}
impl Default for Inventory {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            os: Component::default(),
            cpus: vec![],
            board: Component::default(),
            firmware: Component::default(),
            memory: Memory::default(),
            modules: vec![],
            gpus: vec![],
            drives: vec![],
            batteries: vec![],
            displays: vec![],
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SensorId(pub String);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Temperature,
    Fan,
    Voltage,
    Current,
    Power,
    Energy,
    Clock,
    Load,
    Data,
    Throughput,
    Level,
    Count,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sensor {
    pub id: SensorId,
    pub kind: Kind,
    pub label: String,
    pub unit: Unit,
    pub value: Value<Quantity>,
    pub min: Option<Quantity>,
    pub max: Option<Quantity>,
    pub avg: Option<Quantity>,
    pub source: Source,
    pub stale: bool,
}
impl Sensor {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        kind: Kind,
        value: Value<Quantity>,
        unit: Unit,
        source: Source,
    ) -> Self {
        Self {
            id: SensorId(id.into()),
            label: label.into(),
            kind,
            unit,
            value,
            min: None,
            max: None,
            avg: None,
            source,
            stale: false,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub kind: Kind,
    pub sensors: Vec<Sensor>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub label: String,
    pub groups: Vec<Group>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SensorTree {
    pub devices: Vec<Device>,
}
impl SensorTree {
    pub fn sensors_mut(&mut self) -> impl Iterator<Item = &mut Sensor> {
        self.devices
            .iter_mut()
            .flat_map(|d| &mut d.groups)
            .flat_map(|g| &mut g.sensors)
    }
    pub fn sensors(&self) -> impl Iterator<Item = &Sensor> {
        self.devices
            .iter()
            .flat_map(|d| &d.groups)
            .flat_map(|g| &g.sensors)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SensorFrame {
    pub schema: u32,
    pub elapsed_ms: u64,
    pub tree: SensorTree,
    pub errors: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gpu {
    pub device_key: String,
    pub name: String,
    pub utilization: Option<u64>,
    pub history: Vec<Option<u64>>,
    pub status: String,
    /// Dedicated (or driver-reported) video memory, in bytes.
    pub memory_used: Option<u64>,
    pub memory_total: Option<u64>,
    pub temperature_c: Option<f64>,
    pub power_w: Option<f64>,
    pub clock_mhz: Option<u64>,
    pub encoder: Option<u64>,
    pub decoder: Option<u64>,
}

pub fn safe_text(input: &str) -> String {
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.next() {
                Some('[') => {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' || (next == '\u{1b}' && chars.next() == Some('\\')) {
                            break;
                        }
                    }
                }
                _ => {}
            }
        } else if ch.is_control() {
            output.push(' ');
        } else {
            output.push(ch);
        }
    }
    output
}
