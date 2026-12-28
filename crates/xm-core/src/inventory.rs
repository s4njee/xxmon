//! Minimal foundation inventory. Rich platform decoding belongs to M1.
use crate::{
    model::{Component, CpuPackage, Inventory, Source as Provenance, Value},
    platform::Platform,
    source::{self, Request, Source},
    units::Bytes,
};
fn field(source: &dyn Source, request: Request) -> Value<String> {
    let origin = Provenance::new("native", format!("{request:?}"));
    match source::text(source, request) {
        Ok(value) => Value::known(value, origin),
        Err(e) => Value::missing(e),
    }
}
fn number(source: &dyn Source, name: &str) -> Value<u64> {
    let request = Request::Sysctl(name.into());
    match source::unsigned(source, request) {
        Ok(value) => Value::known(value, Provenance::new("sysctl", name)),
        Err(e) => Value::missing(e),
    }
}

fn map<T, U>(v: Value<T>, f: impl FnOnce(T) -> U) -> Value<U> {
    match v {
        Value::Known { value, source } => Value::known(f(value), source),
        Value::Missing { missing } => Value::missing(missing),
    }
}
pub fn collect(source: &dyn Source) -> Inventory {
    let mut result = Inventory::default();
    result.os.id = "os".into();
    result.board.id = "board".into();
    result.firmware.id = "firmware".into();
    match source.platform() {
        Platform::Macos => {
            result.os.fields.insert(
                "name".into(),
                field(source, Request::Sysctl("kern.ostype".into())),
            );
            result.os.fields.insert(
                "release".into(),
                field(source, Request::Sysctl("kern.osrelease".into())),
            );
            result.board.fields.insert(
                "model".into(),
                field(source, Request::Sysctl("hw.model".into())),
            );
            result.memory.total = map(number(source, "hw.memsize"), Bytes);
            let cpu = CpuPackage {
                name: field(source, Request::Sysctl("machdep.cpu.brand_string".into())),
                cores: map(number(source, "hw.physicalcpu"), |n| n as u32),
                threads: map(number(source, "hw.logicalcpu"), |n| n as u32),
                architecture: field(source, Request::Sysctl("hw.machine".into())),
                ..Default::default()
            };
            result.cpus.push(cpu);
        }
        Platform::Linux => {
            result.os.fields.insert(
                "release".into(),
                field(source, Request::File("/etc/os-release".into())),
            );
            for (field_name, file_name) in [
                ("vendor", "sys_vendor"),
                ("model", "product_name"),
                ("board", "board_name"),
            ] {
                result.board.fields.insert(
                    field_name.into(),
                    field(
                        source,
                        Request::File(format!("/sys/class/dmi/id/{file_name}")),
                    ),
                );
            }
            if let Ok(text) = source::file(source, "/proc/cpuinfo") {
                let at = |name: &str| {
                    text.lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| k.trim() == name)
                        .map(|(_, v)| {
                            Value::known(
                                v.trim().to_owned(),
                                Provenance::new("procfs", format!("/proc/cpuinfo:{name}")),
                            )
                        })
                        .unwrap_or_default()
                };
                result.cpus.push(CpuPackage {
                    name: at("model name"),
                    vendor: at("vendor_id"),
                    ..Default::default()
                });
            }
            result.memory.total = match source::file(source, "/proc/meminfo") {
                Ok(text) => text
                    .lines()
                    .find_map(|l| {
                        l.strip_prefix("MemTotal:")?
                            .split_whitespace()
                            .next()?
                            .parse::<u64>()
                            .ok()?
                            .checked_mul(1024)
                    })
                    .map(|n| {
                        Value::known(
                            Bytes(n),
                            Provenance::new("procfs", "/proc/meminfo:MemTotal"),
                        )
                    })
                    .unwrap_or_default(),
                Err(e) => Value::missing(e),
            };
        }
        Platform::Unsupported => {
            result.os = Component::default();
        }
    }
    result
}
