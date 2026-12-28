use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use xm_core::{
    capture::{Bundle, Entry, Recording, Replay},
    model::*,
    platform::Platform,
    sampler::{Backend, BackendSpec, Sampler, Tracker},
    source::{Request, Source},
    units::*,
};
struct Fake(BTreeMap<Request, Result<Vec<u8>, Missing>>);
impl Source for Fake {
    fn platform(&self) -> Platform {
        Platform::Linux
    }
    fn read(&self, r: &Request) -> Result<Vec<u8>, Missing> {
        self.0.get(r).cloned().unwrap_or(Err(Missing::Absent))
    }
}
fn tree(value: f64) -> SensorTree {
    let source = xm_core::model::Source::new("test", "temp1_input");
    SensorTree {
        devices: vec![Device {
            id: "test".into(),
            label: "test".into(),
            groups: vec![Group {
                kind: Kind::Temperature,
                sensors: vec![Sensor::new(
                    "test/temp1",
                    "CPU",
                    Kind::Temperature,
                    Value::known(Quantity::from(Millidegrees(value as i64)), source.clone()),
                    Unit::Millidegrees,
                    source,
                )],
            }],
        }],
    }
}
#[test]
fn schema_snapshot_round_trips_sources_missing_and_typed_units() {
    let mut inventory = Inventory::default();
    inventory.memory.total = Value::known(
        Bytes(16 << 30),
        xm_core::model::Source::new("sysctl", "hw.memsize"),
    );
    inventory.cpus.push(CpuPackage {
        name: Value::known(
            "Fixture CPU".into(),
            xm_core::model::Source::new("fixture", "name"),
        ),
        microcode: Value::missing(Missing::NeedsPrivilege {
            how: Unlock {
                command: "sudo xhw report".into(),
                reason: "restricted".into(),
            },
        }),
        ..Default::default()
    });
    let json = serde_json::to_string_pretty(&inventory).unwrap() + "\n";
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/inventory-v1.json");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, &json).unwrap();
    }
    assert_eq!(json, std::fs::read_to_string(path).unwrap());
    assert_eq!(serde_json::from_str::<Inventory>(&json).unwrap(), inventory);
}
#[test]
fn capture_redacts_identifiers_preserves_errors_and_never_falls_back() {
    let serial = Request::File("/sys/class/dmi/id/product_serial".into());
    let uuid = Request::File("/sys/class/dmi/id/product_uuid".into());
    let other = Request::File("/sys/class/dmi/id/board_serial".into());
    let source = Recording::new(Arc::new(Fake(BTreeMap::from([
        (serial.clone(), Ok(b"private-serial".to_vec())),
        (uuid.clone(), Err(Missing::Absent)),
        (other.clone(), Ok(b"private-serial".to_vec())),
    ]))));
    assert_eq!(source.read(&serial).unwrap(), b"private-serial");
    source.read(&other).unwrap();
    assert_eq!(source.read(&uuid), Err(Missing::Absent));
    assert!(source.read(&Request::File("/etc/passwd".into())).is_err());
    let bundle = source.bundle();
    assert!(
        !String::from_utf8(serde_json::to_vec(&bundle).unwrap())
            .unwrap()
            .contains("private-serial")
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("machine.tar.zst");
    bundle.save(&path).unwrap();
    assert!(bundle.save(&path).is_err());
    let replay = Replay::new(Bundle::load(&path).unwrap());
    assert_eq!(replay.platform(), Platform::Linux);
    assert_eq!(replay.read(&serial).unwrap(), replay.read(&other).unwrap());
    assert_eq!(replay.read(&uuid), Err(Missing::Absent));
    assert!(replay.read(&Request::File("/proc/cpuinfo".into())).is_err());
}
#[test]
fn replay_cross_platform_inventory_uses_capture_platform() {
    let bundle = Bundle {
        schema: SCHEMA,
        platform: Platform::Linux,
        removed: BTreeMap::new(),
        entries: vec![Entry {
            request: Request::File("/proc/cpuinfo".into()),
            responses: vec![Ok(
                b"model name : Captured AMD CPU\nvendor_id : AuthenticAMD".to_vec(),
            )],
        }],
    };
    let inventory = xm_core::inventory::collect(&Replay::new(bundle));
    assert_eq!(
        inventory.cpus[0].name.get().map(String::as_str),
        Some("Captured AMD CPU")
    );
}
#[test]
fn stats_ignore_gaps_and_stale_values_bound_history_and_reset() {
    let mut tracker = Tracker::new(Duration::from_secs(60)).unwrap();
    for (at, v) in [(0, 10000.0), (60000, 30000.0)] {
        let mut t = tree(v);
        tracker.apply(&mut t, at);
        let s = t.sensors().next().unwrap();
        if at > 0 {
            assert_eq!(s.avg.unwrap().raw, 20000.0);
            assert_eq!(s.min.unwrap().raw, 10000.0);
            assert_eq!(s.max.unwrap().raw, 30000.0);
        }
    }
    let mut stale = tree(99999.0);
    stale.sensors_mut().next().unwrap().stale = true;
    tracker.apply(&mut stale, 120000);
    assert_eq!(stale.sensors().next().unwrap().avg.unwrap().raw, 20000.0);
    for n in 3..30 {
        tracker.apply(&mut tree(20000.0), n * 60000);
    }
    assert_eq!(
        tracker
            .history(&SensorId("test/temp1".into()))
            .unwrap()
            .len(),
        10
    );
    tracker.reset();
    assert!(tracker.history(&SensorId("test/temp1".into())).is_none());
    let mut t = tree(-5000.0);
    tracker.apply(&mut t, 2000000);
    assert_eq!(t.sensors().next().unwrap().avg.unwrap().raw, -5000.0);
}
struct Slow;
impl Backend for Slow {
    fn sample(&mut self) -> Result<SensorTree, String> {
        std::thread::sleep(Duration::from_millis(700));
        Ok(tree(90000.0))
    }
}
struct Fast;
impl Backend for Fast {
    fn sample(&mut self) -> Result<SensorTree, String> {
        Ok(tree(42000.0))
    }
}
#[test]
fn slow_backend_does_not_delay_fast_backend_or_shutdown() {
    let (tx, rx) = mpsc::channel();
    let began = Instant::now();
    let sampler = Sampler::start(
        vec![
            BackendSpec::new("slow", Duration::from_millis(20), || Box::new(Slow)),
            BackendSpec::new("fast", Duration::from_millis(20), || Box::new(Fast)),
        ],
        Duration::from_millis(250),
        move |f| {
            let _ = tx.send(f);
        },
    )
    .unwrap();
    let frame = rx.recv_timeout(Duration::from_millis(500)).unwrap();
    assert!(frame.errors.contains_key("slow"));
    assert_eq!(
        frame
            .tree
            .sensors()
            .next()
            .unwrap()
            .value
            .get()
            .unwrap()
            .raw,
        42000.0
    );
    assert!(began.elapsed() < Duration::from_millis(600));
    let stop = Instant::now();
    drop(sampler);
    assert!(stop.elapsed() < Duration::from_millis(200));
}
#[test]
fn source_allowlist_rejects_processes_traversal_and_personal_files() {
    for path in [
        "/proc/1/cmdline",
        "/etc/passwd",
        "/sys/class/hwmon/../../etc/passwd",
        "relative",
    ] {
        assert!(!Request::File(path.into()).allowed());
    }
    assert!(!Request::Sysctl("kern.hostname".into()).allowed());
}

#[test]
fn capture_loader_rejects_unknown_schema_duplicate_reads_and_extra_members() {
    let dir = tempfile::tempdir().unwrap();
    let entry = Entry {
        request: Request::File("/proc/cpuinfo".into()),
        responses: vec![Ok(b"model name: CPU".to_vec())],
    };
    for (name, schema, entries) in [
        ("schema", 99, vec![entry.clone()]),
        ("duplicate", 1, vec![entry.clone(), entry]),
    ] {
        let path = dir.path().join(name);
        Bundle {
            schema,
            platform: Platform::Linux,
            entries,
            removed: BTreeMap::new(),
        }
        .save(&path)
        .unwrap();
        assert!(Bundle::load(&path).is_err());
    }
    let path = dir.path().join("extra.tar.zst");
    let encoder = zstd::Encoder::new(std::fs::File::create(&path).unwrap(), 1).unwrap();
    let mut archive = tar::Builder::new(encoder);
    for name in ["capture.json", "extra"] {
        let bytes = b"{}";
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        archive
            .append_data(&mut header, name, bytes.as_slice())
            .unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap();
    assert!(Bundle::load(&path).is_err());
}

#[test]
fn captured_reports_and_three_sensor_frames_replay_on_any_platform() {
    for machine in ["apple-silicon-local", "linux-amd"] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(machine);
        let source = Arc::new(Replay::new(
            Bundle::load(&root.join("machine.tar.zst")).unwrap(),
        ));
        let report = xm_core::inventory::collect(source.as_ref());
        let json = serde_json::to_string_pretty(&report).unwrap() + "\n";
        assert_eq!(
            json,
            std::fs::read_to_string(root.join("report.json")).unwrap()
        );
        let mut backend = xm_core::platform::basic::Basic::new(source);
        let mut tracker = Tracker::new(Duration::from_secs(1)).unwrap();
        let mut previous_ids = None;
        for n in 0..3 {
            let mut tree = backend.sample().unwrap();
            tracker.apply(&mut tree, n * 1000);
            let ids = tree.sensors().map(|s| s.id.clone()).collect::<Vec<_>>();
            assert!(!ids.is_empty());
            if let Some(previous) = &previous_ids {
                assert_eq!(&ids, previous);
            }
            previous_ids = Some(ids);
            for sensor in tree.sensors() {
                if let Some(value) = sensor.value.get() {
                    assert!(value.raw.is_finite());
                    assert_eq!(value.unit, sensor.unit);
                    assert!(sensor.min.unwrap().raw <= sensor.avg.unwrap().raw);
                    assert!(sensor.max.unwrap().raw >= sensor.avg.unwrap().raw);
                    assert!(!sensor.source.path.is_empty());
                }
            }
        }
    }
}

#[test]
fn shutdown_interrupts_a_long_backend_budget() {
    let (tx, rx) = mpsc::channel();
    let sampler = Sampler::start(
        vec![BackendSpec::new(
            "slow",
            Duration::from_secs(10),
            move || {
                tx.send(()).unwrap();
                Box::new(Slow)
            },
        )],
        Duration::from_secs(10),
        |_| {},
    )
    .unwrap();
    rx.recv_timeout(Duration::from_secs(1)).unwrap();
    let began = Instant::now();
    drop(sampler);
    assert!(began.elapsed() < Duration::from_millis(250));
}

#[test]
fn capture_scrubs_serial_fields_inside_text_dumps_and_repeated_mac_addresses() {
    let request = Request::File("/proc/cpuinfo".into());
    let bytes=b"Serial\t: owner-private-serial\nmodel name : ARM fixture\naddress : aa:bb:cc:dd:ee:ff\naddress2 : aa:bb:cc:dd:ee:ff\n";
    let recording = Recording::new(Arc::new(Fake(BTreeMap::from([(
        request.clone(),
        Ok(bytes.to_vec()),
    )]))));
    recording.read(&request).unwrap();
    let replay = Replay::new(recording.bundle());
    let text = String::from_utf8(replay.read(&request).unwrap()).unwrap();
    assert!(!text.contains("owner-private-serial"));
    assert!(!text.contains("aa:bb:cc:dd:ee:ff"));
    assert!(text.contains("ARM fixture"));
    let addresses = text
        .lines()
        .filter(|s| s.starts_with("address"))
        .map(|s| s.split(" : ").nth(1).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(addresses[0], addresses[1]);
}
