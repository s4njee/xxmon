use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Linux,
    Macos,
    Unsupported,
}
impl Platform {
    pub fn local() -> Self {
        if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Unsupported
        }
    }
}
pub mod basic;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod macos_sensors;

#[cfg(target_os = "linux")]
pub(crate) mod intel_pmu;
pub mod linux;
#[cfg(target_os = "linux")]
pub(crate) mod nvml;

pub mod drm;
pub mod system;
