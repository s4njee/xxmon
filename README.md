# xxmon

Read-only hardware inventory and sensors for the [Xcalibur suite](https://github.com/s4njee/xcaliburv2). **M0 foundation preview**:
`xhw` is the headless CLI and `xxmon` is a minimal GPUI window over `xm-core`.
The complete identification pages, watch/log UI, SPD decoding and release packaging are still
planned in [plan.md](plan.md).

Build from the repository root with Rust 1.100.1, pinned in `rust-toolchain.toml`. The GUI
supports macOS and Linux. On macOS, install the Xcode command line tools. On Debian or
Ubuntu, install the native GUI build dependencies before building `xxmon`:

```sh
sudo apt-get install build-essential pkg-config libssl-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libwayland-dev libvulkan-dev libx11-xcb-dev libxcb1-dev \
  libfontconfig-dev libfreetype-dev
```

```sh
just build
just test
just check
# Equivalent package scope if just is unavailable:
cargo build --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

The CLI currently provides a minimal summary/report, a single sensor frame and capture:

```sh
cargo run -p xhw -- report --json
cargo run -p xhw -- sensors --json
cargo run -p xhw -- capture -o machine.tar.zst
XM_REPLAY=machine.tar.zst cargo run -p xhw -- report --json
XM_REPLAY=machine.tar.zst cargo run -p xxmon
```

Every inventory value has provenance or a missing reason. JSON carries `schema: 1`.
Linux CPU name/vendor, DMI board/model and total RAM are available; macOS has model, CPU name,
architecture, core/thread counts and total RAM. Other inventory fields explicitly report
unsupported or remain empty collections until M1. The window currently shows CPU and memory.

Linux sensors include raw hwmon temperature/fan/voltage channels and the existing xtop DRM/NVML
GPU readings. macOS uses the moved xtop SMC/IOHID CPU temperature, IOKit GPU utilization and
IOPowerSources battery charge readers. These are foundation adapters, not the full M2 sensor
coverage. See [the hardware matrix](docs/hardware.md) for what was actually checked.

`xm-core` also owns the shared DRM fdinfo decoder, Intel PMU reader, GPU reading type, counter
rates and Linux battery/frequency/CPU-temperature summaries. xtop keeps process enumeration,
its terminal interface and memory/disk/network collectors. xdis's different temperature
selection policy is deferred under GUI-8 in the suite plan.

The sampler accepts 250 ms–60 s intervals (default 1 s), runs each backend on its own worker,
marks late/failed readings stale, and tracks session min/max/mean with bounded ten-minute
history. Reset clears statistics and history. A backend stuck in a native call cannot delay
another backend; shutting down detaches that worker until its call returns.

Captures record one inventory and three one-second sensor samples. They contain allowlisted
hardware read requests and results, never process lists, environment variables or home files.
Known serial/UUID fields receive stable tokens; UUID and MAC text patterns are scrubbed.
Hostnames and usernames are excluded from the current read set. The command prints removal
counts and refuses to overwrite an existing output. Archives contain only `capture.json`, with
schema, platform, read results and removal counts. Loading enforces 64 MiB decompressed JSON and
8 MiB per read; it does not extract files. Replay uses the recorded platform even on another OS,
preserves read failures, and holds the final recorded result after the last sample. Missing
requests fail; they never fall back to live hardware. Native macOS and NVML/PMU calls record
normalized responses; raw IORegistry property dumps and IOReport decoding are later work.

All hardware access is read-only. The CLI never escalates privileges; a denied read is a
`NeedsPrivilege` value. Root-only SMBIOS, SPD, MSR and SMART readers and `xhw doctor` are later
milestones. `xxmon` refuses to run as root. No hardware writes, fan control or helper are present.

Build and test the headless crates separately with `cargo build --locked -p xhw` and
`cargo test --locked -p xm-core -p xhw`. They build without GPUI, Blackbird or mkit.

License: MIT OR Apache-2.0.
