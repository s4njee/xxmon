//! All raw measurements have an explicit unit. Formatting is shared by both frontends.
use serde::{Deserialize, Serialize};
macro_rules! units { ($($name:ident),*) => { $(
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(transparent)] pub struct $name(pub u64);
)* }; }
units!(Hertz, Bytes, Rpm);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Millidegrees(pub i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Millivolts(pub i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Milliwatts(pub i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Millidegrees,
    Millivolts,
    Milliamps,
    Milliwatts,
    Millijoules,
    Rpm,
    Hertz,
    Bytes,
    BytesPerSecond,
    Percent,
    Count,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Quantity {
    pub raw: f64,
    pub unit: Unit,
}
impl Quantity {
    pub fn new(raw: f64, unit: Unit) -> Option<Self> {
        raw.is_finite().then_some(Self { raw, unit })
    }
    pub fn format(self, fahrenheit: bool, binary: bool) -> String {
        match self.unit {
            Unit::Millidegrees if fahrenheit => format!("{:.1} °F", self.raw / 1000.0 * 1.8 + 32.0),
            Unit::Millidegrees => format!("{:.1} °C", self.raw / 1000.0),
            Unit::Millivolts => format!("{:.3} V", self.raw / 1000.0),
            Unit::Milliamps => format!("{:.3} A", self.raw / 1000.0),
            Unit::Milliwatts => format!("{:.2} W", self.raw / 1000.0),
            Unit::Millijoules => format!("{:.2} J", self.raw / 1000.0),
            Unit::Rpm => format!("{:.0} RPM", self.raw),
            Unit::Percent => format!("{:.1}%", self.raw),
            Unit::Count => format!("{:.0}", self.raw),
            Unit::Hertz => format!("{:.2} MHz", self.raw / 1e6),
            Unit::Bytes | Unit::BytesPerSecond => {
                let base: f64 = if binary { 1024.0 } else { 1000.0 };
                let names = if binary {
                    ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]
                } else {
                    ["B", "kB", "MB", "GB", "TB", "PB", "EB"]
                };
                let mut n = self.raw;
                let mut i = 0;
                while n.abs() >= base && i < names.len() - 1 {
                    n /= base;
                    i += 1;
                }
                format!(
                    "{n:.1} {}{}",
                    names[i],
                    if self.unit == Unit::BytesPerSecond {
                        "/s"
                    } else {
                        ""
                    }
                )
            }
        }
    }
}
macro_rules! convert {
    ($name:ident, $unit:ident) => {
        impl From<$name> for Quantity {
            fn from(v: $name) -> Self {
                Self {
                    raw: v.0 as f64,
                    unit: Unit::$unit,
                }
            }
        }
    };
}
convert!(Hertz, Hertz);
convert!(Bytes, Bytes);
convert!(Rpm, Rpm);
convert!(Millidegrees, Millidegrees);
convert!(Millivolts, Millivolts);
convert!(Milliwatts, Milliwatts);
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temperature_and_byte_conversions() {
        assert_eq!(
            Quantity::from(Millidegrees(-10000)).format(true, true),
            "14.0 °F"
        );
        assert_eq!(
            Quantity::from(Bytes(1048576)).format(false, true),
            "1.0 MiB"
        );
        assert_eq!(
            Quantity::from(Bytes(1048576)).format(false, false),
            "1.0 MB"
        );
        assert!(Quantity::new(f64::NAN, Unit::Count).is_none());
    }
}
