//! Backend I/O boundary. Replay has no live fallback. Requests describe reads only.
use crate::model::{Missing, Unlock};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Component, Path},
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "args", rename_all = "snake_case")]
pub enum Request {
    File(String),
    ListDir(String),
    ReadLink(String),
    Canonicalize(String),
    Sysctl(String),
    IoRegistry { class: String, property: String },
    Smc(String),
    IoReport(String),
    Cpuid { leaf: u32, subleaf: u32 },
    Nvml(String),
    Perf(String),
}
impl Request {
    pub fn allowed(&self) -> bool {
        match self {
            Self::File(p) | Self::ListDir(p) | Self::ReadLink(p) | Self::Canonicalize(p) => {
                let path = Path::new(p);
                if !path.is_absolute()
                    || path
                        .components()
                        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
                {
                    return false;
                }
                matches!(
                    p.as_str(),
                    "/proc/cpuinfo"
                        | "/proc/meminfo"
                        | "/proc/stat"
                        | "/etc/os-release"
                        | "/usr/lib/os-release"
                        | "/usr/share/hwdata/pci.ids"
                        | "/usr/share/misc/pci.ids"
                        | "/usr/share/pci.ids"
                ) || [
                    "/sys/class/hwmon",
                    "/sys/class/thermal",
                    "/sys/class/power_supply",
                    "/sys/class/drm",
                    "/sys/class/dmi/id",
                    "/sys/devices/system/cpu",
                    "/sys/devices/platform",
                    "/sys/devices",
                    "/sys/bus/pci/devices",
                    "/sys/block",
                    "/sys/class/powercap",
                    "/run/udev/data",
                ]
                .iter()
                .any(|root| path.starts_with(root))
            }
            Self::Sysctl(s) => {
                s.starts_with("hw.")
                    || s.starts_with("machdep.cpu.")
                    || matches!(
                        s.as_str(),
                        "kern.ostype" | "kern.osrelease" | "kern.osversion"
                    )
            }
            Self::IoRegistry { class, property } => {
                matches!(
                    class.as_str(),
                    "IOHID"
                        | "IOPlatformExpertDevice"
                        | "IOAccelerator"
                        | "AGXAccelerator"
                        | "AppleSmartBattery"
                        | "pmgr"
                ) && matches!(
                    property.as_str(),
                    "summary"
                        | "cpu_temperature"
                        | "model"
                        | "board-id"
                        | "IOPlatformSerialNumber"
                        | "IOPlatformUUID"
                        | "PerformanceStatistics"
                        | "gpu-core-count"
                        | "manufacturer"
                )
            }
            Self::Smc(s) => s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphanumeric()),
            Self::IoReport(s) => matches!(s.as_str(), "energy" | "frequency"),
            Self::Cpuid { .. } => true,
            Self::Perf(s) => {
                s.len() == 12
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            }
            Self::Nvml(s) => matches!(s.as_str(), "devices" | "sensors"),
        }
    }
}
pub trait Source: Send + Sync {
    fn platform(&self) -> crate::platform::Platform {
        crate::platform::Platform::local()
    }
    fn read(&self, request: &Request) -> Result<Vec<u8>, Missing>;
}
pub fn file(source: &dyn Source, path: &str) -> Result<String, Missing> {
    String::from_utf8(source.read(&Request::File(path.into()))?)
        .map(|s| s.trim_matches(char::from(0)).trim().to_owned())
        .map_err(|e| Missing::Failed(e.to_string()))
}
pub fn text(source: &dyn Source, request: Request) -> Result<String, Missing> {
    String::from_utf8(source.read(&request)?)
        .map(|s| s.trim_matches(char::from(0)).trim().to_owned())
        .map_err(|e| Missing::Failed(e.to_string()))
}
/// Decode the fixed-width little-endian integer returned by a numeric sysctl.
pub fn unsigned(source: &dyn Source, request: Request) -> Result<u64, Missing> {
    let bytes = source.read(&request)?;
    match bytes.len() {
        4 => Ok(u32::from_le_bytes(bytes.try_into().unwrap()) as u64),
        8 => Ok(u64::from_le_bytes(bytes.try_into().unwrap())),
        _ => Err(Missing::Failed("invalid numeric sysctl".into())),
    }
}
pub fn list(source: &dyn Source, path: &str) -> Vec<String> {
    source
        .read(&Request::ListDir(path.into()))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub const MAX_READ: u64 = 8 * 1024 * 1024;
#[derive(Default)]
pub struct Live;
fn io_error(error: std::io::Error) -> Missing {
    match error.kind() {
        std::io::ErrorKind::NotFound => Missing::Absent,
        std::io::ErrorKind::PermissionDenied => Missing::NeedsPrivilege {
            how: Unlock {
                command: "sudo xhw report".into(),
                reason: "source requires elevated read permission".into(),
            },
        },
        _ => Missing::Failed(error.to_string()),
    }
}
impl Source for Live {
    fn read(&self, request: &Request) -> Result<Vec<u8>, Missing> {
        if !request.allowed() {
            return Err(Missing::Failed("read outside hardware allowlist".into()));
        }
        match request {
            Request::File(path) => {
                // Resolve symlinks before opening, so a hardware link cannot escape the allowlist.
                let real = std::fs::canonicalize(path).map_err(io_error)?;
                if !Request::File(real.to_string_lossy().into()).allowed() {
                    return Err(Missing::Failed("symlink outside hardware allowlist".into()));
                }
                let mut bytes = Vec::new();
                std::fs::File::open(real)
                    .map_err(io_error)?
                    .take(MAX_READ + 1)
                    .read_to_end(&mut bytes)
                    .map_err(io_error)?;
                if bytes.len() as u64 > MAX_READ {
                    return Err(Missing::Failed("hardware read exceeds size limit".into()));
                }
                Ok(bytes)
            }
            Request::ListDir(path) => {
                let mut names = std::fs::read_dir(path)
                    .map_err(io_error)?
                    .filter_map(Result::ok)
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                names.sort();
                serde_json::to_vec(&names).map_err(|e| Missing::Failed(e.to_string()))
            }
            Request::ReadLink(path) => std::fs::read_link(path)
                .map(|p| p.to_string_lossy().as_bytes().to_vec())
                .map_err(io_error),
            Request::Canonicalize(path) => std::fs::canonicalize(path)
                .map(|p| p.to_string_lossy().as_bytes().to_vec())
                .map_err(io_error),
            #[cfg(target_os = "macos")]
            Request::IoRegistry { class, property } => {
                crate::platform::macos::read_registry(class, property)
            }
            #[cfg(target_os = "macos")]
            Request::Smc(key) => crate::platform::macos_sensors::read_key(key),
            #[cfg(target_os = "linux")]
            Request::Nvml(_) => crate::platform::nvml::read(),
            #[cfg(target_os = "linux")]
            Request::Perf(pci) => crate::platform::intel_pmu::read(pci),
            Request::Sysctl(name) => sysctl(name),
            Request::Cpuid { leaf, subleaf } => cpuid(*leaf, *subleaf),
            _ => Err(Missing::Unsupported),
        }
    }
}
#[cfg(target_os = "macos")]
fn sysctl(name: &str) -> Result<Vec<u8>, Missing> {
    let name = std::ffi::CString::new(name).map_err(|e| Missing::Failed(e.to_string()))?;
    let mut len = 0;
    // SAFETY: NUL-terminated name; null newp means read only. Size bounds the output buffer.
    unsafe {
        if libc::sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        if len as u64 > MAX_READ {
            return Err(Missing::Failed("sysctl exceeds size limit".into()));
        }
        let mut b = vec![0; len];
        if libc::sysctlbyname(
            name.as_ptr(),
            b.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return Err(io_error(std::io::Error::last_os_error()));
        }
        b.truncate(len);
        Ok(b)
    }
}
#[cfg(not(target_os = "macos"))]
fn sysctl(_: &str) -> Result<Vec<u8>, Missing> {
    Err(Missing::Unsupported)
}
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn cpuid(leaf: u32, subleaf: u32) -> Result<Vec<u8>, Missing> {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::__cpuid_count;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::__cpuid_count;
    let r = __cpuid_count(leaf, subleaf);
    Ok([r.eax, r.ebx, r.ecx, r.edx]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect())
}
#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
fn cpuid(_: u32, _: u32) -> Result<Vec<u8>, Missing> {
    Err(Missing::Unsupported)
}
