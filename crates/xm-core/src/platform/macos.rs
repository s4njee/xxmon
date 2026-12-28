//! Native IOKit GPU and battery readers moved from xtop. No process enumeration.
use std::{
    ffi::{c_char, c_void},
    ptr,
};
pub(crate) type Cf = *const c_void;
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    pub(crate) fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingServices(port: u32, matching: Cf, iterator: *mut u32) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryCreateCFProperty(entry: u32, key: Cf, allocator: Cf, options: u32) -> Cf;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: Cf, text: *const c_char, encoding: u32) -> Cf;
    fn CFRelease(value: Cf);
    pub(crate) fn CFGetTypeID(value: Cf) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFDictionaryGetValue(dict: Cf, key: Cf) -> Cf;
    fn CFNumberGetValue(number: Cf, kind: i32, value: *mut c_void) -> bool;
}

pub(crate) struct Object(pub(crate) u32);
impl Drop for Object {
    fn drop(&mut self) {
        unsafe {
            IOObjectRelease(self.0);
        }
    }
}
pub(crate) struct OwnedCf(pub(crate) Cf);
impl Drop for OwnedCf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CFRelease(self.0);
            }
        }
    }
}

/// Owns the selected accelerator's send right for the sampler's lifetime.
/// Missing/failed services are retried with backoff, including after hot unplug.
#[derive(Default)]
pub struct NativeGpuProbe {
    service: Option<Object>,
    retry_at: Option<std::time::Instant>,
    #[cfg(test)]
    discoveries: usize,
}

impl NativeGpuProbe {
    pub fn sample(&mut self) -> Result<crate::model::Gpu, String> {
        if let Some(service) = &self.service {
            if let Some(gpu) = gpu_statistics(service) {
                return Ok(gpu);
            }
            self.service = None; // releases a stale service before rediscovery
        }
        let now = std::time::Instant::now();
        if self.retry_at.is_some_and(|at| now < at) {
            return Err("GPU utilization unavailable via IOKit".into());
        }
        self.retry_at = Some(now + std::time::Duration::from_secs(5));
        #[cfg(test)]
        {
            self.discoveries += 1;
        }
        // SAFETY: matching consumes its dictionary; iterator and services are
        // owned send rights released by Object, including on error paths.
        unsafe {
            let matching = IOServiceMatching(c"IOAccelerator".as_ptr());
            if matching.is_null() {
                return Err("IOKit matching failed".into());
            }
            let mut iterator = 0;
            let result = IOServiceGetMatchingServices(0, matching, &mut iterator);
            if result != 0 {
                return Err(format!("IOKit error {result:#x}"));
            }
            let iterator = Object(iterator);
            loop {
                let service = IOIteratorNext(iterator.0);
                if service == 0 {
                    break;
                }
                let service = Object(service);
                if let Some(gpu) = gpu_statistics(&service) {
                    self.service = Some(service);
                    self.retry_at = None;
                    return Ok(gpu);
                }
            }
        }
        Err("GPU utilization unavailable via IOKit".into())
    }
}

pub(crate) fn cf_key(text: &std::ffi::CStr) -> Option<OwnedCf> {
    // SAFETY: the input is NUL-terminated UTF-8, the result is owned.
    let key = OwnedCf(unsafe { CFStringCreateWithCString(ptr::null(), text.as_ptr(), 0x08000100) });
    (!key.0.is_null()).then_some(key)
}

fn gpu_statistics(service: &Object) -> Option<crate::model::Gpu> {
    let key = cf_key(c"PerformanceStatistics")?;
    // SAFETY: the live service and CF key are owned; property is a new reference.
    let stats =
        OwnedCf(unsafe { IORegistryEntryCreateCFProperty(service.0, key.0, ptr::null(), 0) });
    parse_gpu_statistics(&stats)
}

fn parse_gpu_statistics(stats: &OwnedCf) -> Option<crate::model::Gpu> {
    // SAFETY: non-null CF references are valid, and the type is checked before
    // calling CFDictionaryGetValue in dictionary_number.
    if stats.0.is_null() || unsafe { CFGetTypeID(stats.0) != CFDictionaryGetTypeID() } {
        return None;
    }
    let utilization = dictionary_number(stats, c"Device Utilization %")?;
    if utilization > 100 {
        return None;
    }
    // Apple Silicon reports GPU allocations in shared system memory. There is
    // no dedicated VRAM capacity, so leave the total unknown rather than using
    // all system RAM as a fictitious VRAM total. AMD uses different byte keys.
    let memory_used = dictionary_number(stats, c"In use system memory")
        .or_else(|| dictionary_number(stats, c"inUseVidMemoryBytes"));
    Some(crate::model::Gpu {
        name: "GPU / IOKit".into(),
        utilization: Some(utilization),
        memory_used,
        temperature_c: dictionary_number(stats, c"Temperature(C)").map(|v| v as f64),
        power_w: dictionary_number(stats, c"Total Power(W)").map(|v| v as f64),
        clock_mhz: dictionary_number(stats, c"Core Clock(MHz)"),
        encoder: dictionary_number(stats, c"Video Encoder Utilization %").filter(|v| *v <= 100),
        decoder: dictionary_number(stats, c"Video Decoder Utilization %").filter(|v| *v <= 100),
        status: "IOKit Device Utilization %".into(),
        ..Default::default()
    })
}

fn dictionary_number(dictionary: &OwnedCf, key: &std::ffi::CStr) -> Option<u64> {
    let key = cf_key(key)?;
    // SAFETY: caller verified the dictionary type. Values are borrowed for no
    // longer than the owned dictionary; only nonnegative CFNumbers are read.
    unsafe {
        let number = CFDictionaryGetValue(dictionary.0, key.0);
        if number.is_null() || CFGetTypeID(number) != CFNumberGetTypeID() {
            return None;
        }
        let mut value = 0i64;
        (CFNumberGetValue(number, 4, (&mut value as *mut i64).cast()) && value >= 0)
            .then_some(value as u64)
    }
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> Cf;
    fn IOPSCopyPowerSourcesList(info: Cf) -> Cf;
    fn IOPSGetPowerSourceDescription(info: Cf, source: Cf) -> Cf;

}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub(crate) fn CFArrayGetCount(array: Cf) -> isize;
    pub(crate) fn CFArrayGetValueAtIndex(array: Cf, index: isize) -> Cf;
    fn CFBooleanGetValue(value: Cf) -> bool;
    fn CFBooleanGetTypeID() -> usize;
    pub(crate) fn CFStringGetCString(
        value: Cf,
        buffer: *mut c_char,
        size: isize,
        encoding: u32,
    ) -> bool;
    pub(crate) fn CFStringGetTypeID() -> usize;
}
fn dictionary_string(dict: Cf, key: &std::ffi::CStr) -> Option<String> {
    let key = cf_key(key)?;
    // SAFETY: caller provides a dictionary; a checked borrowed CFString is copied.
    unsafe {
        let value = CFDictionaryGetValue(dict, key.0);
        if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
            return None;
        }
        let mut text = [0i8; 1024];
        CFStringGetCString(value, text.as_mut_ptr(), text.len() as isize, 0x08000100)
            .then(|| c_text(&text))
    }
}
fn dictionary_bool(dict: Cf, key: &std::ffi::CStr) -> Option<bool> {
    let key = cf_key(key)?;
    // SAFETY: caller provides a dictionary and type is checked before decoding.
    unsafe {
        let value = CFDictionaryGetValue(dict, key.0);
        (!value.is_null() && CFGetTypeID(value) == CFBooleanGetTypeID())
            .then(|| CFBooleanGetValue(value))
    }
}
fn native_battery() -> Option<(u64, String)> {
    // SAFETY: IOPS copy results are owned; descriptions are borrowed from info.
    unsafe {
        let info = OwnedCf(IOPSCopyPowerSourcesInfo());
        if info.0.is_null() {
            return None;
        }
        let list = OwnedCf(IOPSCopyPowerSourcesList(info.0));
        if list.0.is_null() {
            return None;
        }
        let mut percentages = Vec::new();
        let mut charging = false;
        let mut on_ac = false;
        for i in 0..CFArrayGetCount(list.0) {
            let desc = IOPSGetPowerSourceDescription(info.0, CFArrayGetValueAtIndex(list.0, i));
            if desc.is_null() || CFGetTypeID(desc) != CFDictionaryGetTypeID() {
                continue;
            }
            if dictionary_string(desc, c"Type").as_deref() != Some("InternalBattery") {
                continue;
            }
            // Wrap only for the numeric reader; description is not owned here.
            let desc = std::mem::ManuallyDrop::new(OwnedCf(desc));
            if let Some((now, full)) = dictionary_number(&desc, c"Current Capacity")
                .zip(dictionary_number(&desc, c"Max Capacity"))
                && full > 0
            {
                percentages.push((now.saturating_mul(100) / full).min(100));
                on_ac |=
                    dictionary_string(desc.0, c"Power Source State").as_deref() == Some("AC Power");
                charging |= dictionary_bool(desc.0, c"Is Charging").unwrap_or(false);
            }
        }
        (!percentages.is_empty()).then(|| {
            (
                percentages.iter().sum::<u64>() / percentages.len() as u64,
                if charging {
                    "Charging"
                } else if on_ac {
                    "Full / AC"
                } else {
                    "Discharging"
                }
                .into(),
            )
        })
    }
}
fn c_text(raw: &[c_char]) -> String {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Source-backed compatibility adapter used by xtop and xxmon.
pub struct GpuProbe {
    source: std::sync::Arc<dyn crate::source::Source>,
}
impl Default for GpuProbe {
    fn default() -> Self {
        Self::new(std::sync::Arc::new(crate::source::Live))
    }
}
impl GpuProbe {
    pub fn new(source: std::sync::Arc<dyn crate::source::Source>) -> Self {
        Self { source }
    }
    pub fn sample(&mut self) -> Result<crate::model::Gpu, String> {
        let bytes = self
            .source
            .read(&crate::source::Request::IoRegistry {
                class: "IOAccelerator".into(),
                property: "PerformanceStatistics".into(),
            })
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    }
}
pub fn battery() -> Option<(u64, String)> {
    let b = crate::source::Source::read(
        &crate::source::Live,
        &crate::source::Request::IoRegistry {
            class: "AppleSmartBattery".into(),
            property: "summary".into(),
        },
    )
    .ok()?;
    serde_json::from_slice(&b).ok()
}
pub(crate) fn read_registry(class: &str, property: &str) -> Result<Vec<u8>, crate::model::Missing> {
    use crate::model::Missing;
    match (class, property) {
        ("IOAccelerator", "PerformanceStatistics") => {
            thread_local! {static PROBE: std::cell::RefCell<NativeGpuProbe>=std::cell::RefCell::new(NativeGpuProbe::default());}
            let result = PROBE
                .with(|p| p.borrow_mut().sample())
                .map_err(Missing::Failed)?;
            serde_json::to_vec(&result).map_err(|e| Missing::Failed(e.to_string()))
        }
        ("AppleSmartBattery", "summary") => {
            serde_json::to_vec(&native_battery().ok_or(Missing::Absent)?)
                .map_err(|e| Missing::Failed(e.to_string()))
        }
        ("IOHID", "cpu_temperature") => {
            serde_json::to_vec(&super::macos_sensors::native_temperature().ok_or(Missing::Absent)?)
                .map_err(|e| Missing::Failed(e.to_string()))
        }
        _ => Err(Missing::Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn CFDataCreate(allocator: Cf, bytes: *const u8, length: isize) -> Cf;
        fn CFPropertyListCreateWithData(
            allocator: Cf,
            data: Cf,
            options: usize,
            format: *mut isize,
            error: *mut Cf,
        ) -> Cf;
    }

    fn statistics(entries: &str) -> OwnedCf {
        let xml = format!("<plist version=\"1.0\"><dict>{entries}</dict></plist>");
        // SAFETY: CFData copies valid bytes; property-list parsing produces a
        // new immutable owned object and does not retain the source buffer.
        unsafe {
            let data = OwnedCf(CFDataCreate(ptr::null(), xml.as_ptr(), xml.len() as isize));
            assert!(!data.0.is_null());
            let value = OwnedCf(CFPropertyListCreateWithData(
                ptr::null(),
                data.0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            ));
            assert!(!value.0.is_null());
            value
        }
    }

    #[test]
    fn gpu_statistics_read_shared_memory_without_inventing_a_capacity() {
        let stats = statistics(
            "<key>Device Utilization %</key><integer>42</integer><key>In use system memory</key><integer>1073741824</integer>",
        );
        let gpu = parse_gpu_statistics(&stats).unwrap();
        assert_eq!(gpu.utilization, Some(42));
        assert_eq!(gpu.memory_used, Some(1073741824));
        assert_eq!(gpu.memory_total, None);
        let stats = statistics(
            "<key>Device Utilization %</key><integer>0</integer><key>inUseVidMemoryBytes</key><integer>4096</integer>",
        );
        assert_eq!(
            parse_gpu_statistics(&stats).unwrap().memory_used,
            Some(4096)
        );
    }

    #[test]
    fn gpu_statistics_reject_invalid_utilization_and_optional_memory() {
        for value in [
            "<integer>-1</integer>",
            "<integer>101</integer>",
            "<string>50</string>",
        ] {
            let stats = statistics(&format!("<key>Device Utilization %</key>{value}"));
            assert!(parse_gpu_statistics(&stats).is_none());
        }
        for memory in [
            "",
            "<key>In use system memory</key><integer>-1</integer>",
            "<key>In use system memory</key><string>4096</string>",
        ] {
            let stats = statistics(&format!(
                "<key>Device Utilization %</key><integer>100</integer>{memory}"
            ));
            assert_eq!(parse_gpu_statistics(&stats).unwrap().memory_used, None);
        }
    }

    #[test]
    fn live_gpu_probe_reuses_service_or_backs_off_when_unavailable() {
        let mut probe = NativeGpuProbe::default();
        let first = probe.sample();
        let service = probe.service.as_ref().map(|s| s.0);
        let second = probe.sample();
        assert_eq!(probe.discoveries, 1);
        assert_eq!(probe.service.as_ref().map(|s| s.0), service);
        assert_eq!(first.is_ok(), second.is_ok());
        if let Ok(gpu) = second {
            eprintln!(
                "cached IOKit GPU: utilization={:?} memory_used={:?}",
                gpu.utilization, gpu.memory_used
            );
            assert!(gpu.utilization.is_some_and(|value| value <= 100));
        }
    }
}
