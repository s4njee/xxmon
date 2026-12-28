# xxmon plan: hardware identification and sensors

xxmon is the suite's hardware app. It does two jobs that usually take two Windows tools:

- **Identify** the machine the way CPU-Z does: the CPU down to its stepping and caches, the board
  and firmware, the memory and each module's SPD, the graphics, drives and battery.
- **Watch** it the way HWMonitor does: every temperature, fan, voltage, power, clock and load the
  machine exposes, as a tree with current, minimum and maximum, with graphs and logging.

It ships as two binaries over one headless engine:

| Binary | What | Built on |
|---|---|---|
| `xxmon` | The desktop app | GPUI, mkit through Blackbird (`crates/gui/blackbird`) |
| `xhw` | The command line: reports, sensor tables, live watch, logs, JSON | x-term, no GPUI |
| `xm-core` | The engine: inventory, sensors, platform backends, capture and replay | no UI |

v1 supports **macOS** (Apple Silicon and Intel) and **Linux** (x86-64 first, then arm64).
**Windows** is v2 (§4.12).

Implementation started 2026-12-10. Work is scoped to the current milestone, M0;
README.md describes implemented behavior and remaining gaps.

> **For agents.** Stories use the suite's form (root `plan.md`): *As a user, I want …, so that …*,
> then acceptance criteria (AC). Sizes: **S** (a day or two), **M** (about a week), **L** (more).
> Priorities: **P0** (blocks other work), **P1** (v1), **P2** (after v1), **P3** (someday).
> Work the milestone marked current in §6.

---

## 1. What it learns from

| Tool | What it does well | What xxmon takes |
|---|---|---|
| CPU-Z | One page per part, every identifying field on one screen, a text/HTML report | The pages (CPU, Caches, Mainboard, Memory, SPD, Graphics), the report, a small bench |
| HWMonitor | One tree of every sensor, grouped by device and kind, with Value / Min / Max | The Sensors page and `xhw sensors`, min/max that survive a restart, logging |
| HWiNFO | Effective clocks, averages, per-sensor graphs, alerts, CSV logs | Averages, graphs, thresholds, the CSV and NDJSON log |
| lm-sensors (`sensors`, `sensors3.conf`) | Chip labels and scaling on Linux | Its label, ignore and compute rules, honored on Linux (MS-3) |
| macmon, asitop, powermetrics | Apple Silicon power and cluster frequencies from IOReport, without root | The Apple Silicon sensor backend (MS-5) |
| `lscpu`, `dmidecode`, `decode-dimms`, `inxi`, fastfetch | Linux identification, each for one part | One inventory with every field's source |
| xtop (this suite) | Live CPU, GPU, battery and sensor collection on both platforms, no helpers | Its collectors move into `xm-core` and both tools share them (MZ-1) |

xxmon's look is its own: Blackbird themes and mkit components, not CPU-Z's or HWMonitor's
layouts, colors or vendor logos. Vendors appear as text, never as trademarked logos.

## 2. Principles

1. **Every value says where it came from.** A field is a value with its source (`sysctl
   hw.l2cachesize`, `/sys/class/hwmon/hwmon3/temp1_input`, `SMC TC0P`, `SPD byte 18`), or a
   reason it is missing: not present on this machine, not supported yet, needs root, or the read
   failed. `xhw --explain` and a tooltip in xxmon show it. A blank is never silent.
2. **Read-only, always.** xxmon never writes to hardware: no SMBus writes, no MSR writes, no fan
   control, no overclocking. This is what makes it safe to run as root when the user chooses to.
3. **Unprivileged by default.** Everything a normal user can read, xxmon reads. What needs root is
   listed (`xhw doctor`) with the exact way to unlock it, and the GUI never runs as root (§4.10).
4. **Engines are libraries** (suite principle 4). `xm-core` has no UI. `xhw` and `xxmon` are thin.
   xtop uses the same collectors.
5. **Cheap to leave open.** At the default 1 s interval, sampling costs under 1% of one core and
   the window redraws only when a sample arrives. Slow sources (SMBIOS, SPD, SMART) are read once
   and cached; nothing blocks the UI thread.
6. **Testable without the hardware.** Every backend reads through a source trait that can replay a
   captured tree (sysfs, procfs, sysctl, IORegistry, SMC keys). A bug report is an `xhw capture`
   bundle that becomes a fixture (MF-3).
7. **The suite contract.** Exit codes, `--progress=json` where it applies, `--json` everywhere,
   x-config (`xxmon.toml`), x-term themes, man pages and completions, MIT OR Apache-2.0.

## 3. Shape

### 3.1 Crates

```
xxmon/
  plan.md  README.md  justfile
  crates/
    xm-core/     engine: model, inventory, sensors, sampler, capture/replay, platform backends
      src/model/       Inventory, Sensor tree, Value<T> with Source and Missing reasons
      src/inventory/   cpu, cache, board, memory, spd, gpu, storage, battery, os
      src/sensors/     tree, sampler, min/max/avg, history, units, label rules
      src/platform/    linux/ (sysfs, procfs, cpuid, dmi, udev db, hwmon, drm, nvml, powercap)
                       macos/ (sysctl, IORegistry, SMC, IOHID, IOReport, IOPowerSources, Metal)
                       x86/   (CPUID decoding shared by both OSes)
      src/source.rs    the read trait: live, or replay from a capture
      data/            cpu codenames, Apple chip table, JEP106 vendors, sensor label rules
    xm-ui/       GPUI views over xm-core (pages, sensor tree, graphs); depends on blackbird, mkit
    xxmon/       the app binary: window, menus, settings, packaging
    xhw/         the CLI binary
  fixtures/      captured machines (anonymized), with golden reports
  man/  completions/
```

`xm-core` and `xhw` may not depend on GPUI or mkit (suite §3.3). Only `xm-ui` and `xxmon` do.

### 3.2 The model

```rust
enum Value<T> { Known { value: T, source: Source }, Missing(Missing) }
enum Missing { Absent, Unsupported, NeedsPrivilege { how: Unlock }, Failed(String) }

struct Inventory { os, cpus: Vec<CpuPackage>, board, firmware, memory, modules: Vec<Module>,
                   gpus, drives, batteries, displays }        // read once, refreshable
struct SensorTree { devices: Vec<Device> }                     // Device → Group(kind) → Sensor
struct Sensor { id: SensorId, kind: Kind, label, unit, value, min, max, avg, source }
```

- `SensorId` is stable across runs and reboots (`hwmon:nct6798.0/temp2`, `smc:TC0P`,
  `ioreport:ecpu/power`, `nvml:0000:01:00.0/temp`). Min/max, pins, thresholds, renames and log
  columns key on it.
- Kinds: temperature, fan, voltage, current, power, energy, clock, load/utilization, data
  (bytes), throughput, level (battery %, wear), and count.
- Inventory and sensors are serde types; `--json` output is their schema, versioned (`"schema": 1`).

### 3.3 Sources by platform (v1)

What each part reads, and what needs root. *Root* means `sudo xhw` or the helper (MP-2).

| Part | macOS | Linux |
|---|---|---|
| CPU identity | `sysctl machdep.cpu.*`, `hw.perflevel*`, `hw.optional.arm.FEAT_*`; CPUID on Intel | CPUID (x86, `raw-cpuid`), `/proc/cpuinfo`, `midr_el1` (arm64), microcode |
| Topology, caches | `hw.perflevelN.{physicalcpu,l1dcachesize,l2cachesize,cpusperl2}`, `hw.cachelinesize` | `/sys/devices/system/cpu/cpu*/topology`, `cache/index*`; CPUID leaf 4 / 0x8000001D |
| Clocks | Apple Silicon: IORegistry `pmgr` DVFS tables + IOReport residency; Intel: `hw.cpufrequency`, SMC | `cpufreq/scaling_cur_freq`; effective clock from APERF/MPERF (*root*) |
| Board, firmware | IORegistry `IOPlatformExpertDevice` (model, board-id), boot ROM version | `/sys/class/dmi/id/*` (serials are *root*), SMBIOS tables (*root*) |
| Memory | `hw.memsize`; type and vendor from IORegistry, else `system_profiler` (decision 4) | udev's `dmi_memory_id` properties (unprivileged, systemd ≥ 248), else SMBIOS type 17 (*root*) |
| SPD | none: Apple Silicon memory is on package (shown as such) | `ee1004` (DDR4) and `spd5118` (DDR5) eeprom in sysfs, where the kernel bound them |
| GPU | IORegistry `AGXAccelerator` / `IOAccelerator`, Metal device; utilization from xtop's collector | PCI + `pci.ids`, DRM sysfs (amdgpu, i915, xe), NVML at runtime, PCIe link speed and width |
| Sensors | SMC keys, IOHID temperature services, IOReport energy and frequency | hwmon (`/sys/class/hwmon`), thermal zones, powercap/RAPL (*root* since 2020), NVML, amdgpu |
| Drives | IOKit storage properties; NVMe SMART through `IONVMeSMARTInterface` (to verify) | `/sys/block`, NVMe sysfs, hwmon `nvme`/`drivetemp`; SMART log (*root* on most kernels) |
| Battery | `AppleSmartBattery`, IOPowerSources | `/sys/class/power_supply` |

---

## 4. Epics

IDs are new to this plan. Stories within an epic are in priority order.

### 4.1 MF: foundation · P0

**MF-1: Crates in the workspace.** S · P0 · **Done 2026-12-10**
*As a developer, I want xxmon's four crates in the suite workspace with a justfile, so that it
builds and tests like every other project.*
- AC: `xxmon/crates/{xm-core,xm-ui,xxmon,xhw}` are workspace members; `just build`, `just test`,
  `just check` pass `-p` for these four only (as xxtract's justfile does).
- AC: CI's project picker (MONO-4) builds and tests xxmon on Linux x86-64 and macOS arm64.
- AC: the dependency rule check fails if `xm-core` or `xhw` gains GPUI or mkit.
- AC: `xhw` is checked against the Arch, Debian and Homebrew indexes (suite §2.1) before it is
  fixed; the result goes in §8.

**MF-2: The model.** M · P0 · **Done 2026-12-10**
*As a developer, I want one model for inventory and sensors, with sources and missing reasons, so
that the CLI, the GUI and tests all agree on what a value means.*
- AC: `Value<T>`, `Source`, `Missing`, `Inventory`, `SensorTree`, `Sensor`, `SensorId` as in §3.2.
- AC: units are typed (millidegrees, millivolts, milliwatts, RPM, Hz, bytes) and formatted in one
  place: °C or °F, SI or binary bytes, fixed decimals per kind.
- AC: the JSON schema is versioned and has a snapshot test.

**MF-3: Capture and replay.** M · P0
*As a developer, I want every backend to read through a source I can replace with a recording,
so that I can test machines I do not own and turn a bug report into a fixture.*
- AC: a `Source` trait covers file reads (sysfs, procfs, udev db), sysctl, IORegistry property
  dumps, SMC key reads, IOReport samples, CPUID leaves and NVML calls.
- AC: `xhw capture -o machine.tar.zst` records every read one inventory and three sensor samples
  make, with serials, UUIDs, MAC addresses, hostnames and user names replaced by stable tokens.
  It prints what it removed and never captures process lists or file contents outside the list.
- AC: `XM_REPLAY=machine.tar.zst xhw report` and the same for xxmon run entirely from the capture.
- AC: `fixtures/` starts with the owner's machines (Linux/AMD with RX 9070 and Raphael iGPU, an
  Intel Mac, an Apple Silicon laptop), each with a golden `xhw report --json`.

**MF-4: The sampler.** S · P0 · **Done 2026-12-10**
*As a developer, I want one background sampler for sensors, so that the CLI watch, the GUI and
logging share timing and cost.*
- AC: a worker thread samples at a set interval (default 1 s, 250 ms to 60 s) and hands a
  `SensorFrame` to a callback; the UI is woken, never polled. xtop's `Sampler` is the model.
- AC: each backend has a time budget; a slow or failing backend marks its sensors stale and the
  rest keep updating.
- AC: min, max and average are kept per `SensorId` from the start of the session, resettable.
- AC: history is a bounded ring per sensor (default 10 minutes at the sample rate).

### 4.2 MC: CPU and caches · P1

**MC-1: x86 CPU identity.** M · P1
*As a user, I want the CPU's name, vendor, family, model, stepping, codename, process,
microcode and instruction sets, so that I know exactly which part I have.*
- AC: CPUID decodes vendor, brand string, family / model / stepping and their extended forms,
  and feature flags (SSE through AVX-512 and AVX10, AES, SHA, VT-x/AMD-V, and the rest) on both
  OSes, on Intel and AMD.
- AC: codename, process node and socket come from `data/cpu.toml`, keyed by vendor, family,
  model and stepping; an unknown part shows "unknown codename" with the raw ids.
- AC: microcode revision on Linux (`/proc/cpuinfo`) and on Intel macOS (`machdep.cpu.microcode_version`).
- AC: hybrid parts (Alder Lake and later) report each core type and its count.

**MC-2: Apple Silicon identity.** M · P1
*As a user on Apple Silicon, I want the chip, its clusters, core counts, GPU cores, process and
supported ISA features, so that the CPU page means something on a Mac.*
- AC: chip name from the brand string (Apple M1 … M5, Pro, Max, Ultra); performance and
  efficiency clusters from `hw.perflevel*` with core counts and per-cluster L2.
- AC: ISA features from `hw.optional.arm.FEAT_*` (and `hw.optional.arm.caps` where present).
- AC: `data/apple.toml` adds process node, GPU core count fallback and memory type per chip and
  `hw.model`; unknown chips show raw values.
- AC: each cluster's frequency range from the `pmgr` DVFS table in IORegistry.

**MC-3: arm64 Linux identity.** S · P2
*As a user on an arm64 Linux machine, I want the implementer and part decoded, so that a
Raspberry Pi or an Ampere server is named properly.*
- AC: `midr_el1` per core is decoded with an implementer / part table (as `lscpu` does); mixed
  clusters (big.LITTLE) are reported per core type; device-tree `compatible` names the SoC.

**MC-4: Topology and caches.** S · P1
*As a user, I want packages, cores, threads, and every cache level with size, associativity, line
size and how many cores share it, so that I can read the Caches page as CPU-Z shows it.*
- AC: Linux from sysfs cache `index*` (cross-checked with CPUID); macOS from `hw.perflevel*`
  and `hw.cachelinesize`; Intel macOS also from CPUID leaf 4.
- AC: each cache shows "×N" for instances (e.g. 8 × 32 KiB L1D).

**MC-5: Live clocks, multiplier and voltage.** M · P1
*As a user, I want each core's current clock, and the multiplier, bus clock and core voltage where
the machine exposes them, so that the CPU page is live like CPU-Z's.*
- AC: Linux: per-core `scaling_cur_freq`; base and max from `cpuinfo_*_freq`; bus clock 100 MHz
  unless the platform says otherwise; Vcore from a hwmon input labeled as such (MS-3).
- AC: Linux as root: effective clock per core from APERF/MPERF, read only (MP-1 lists it).
- AC: Apple Silicon: per-cluster average frequency from IOReport residency weighted by the DVFS
  table; voltage from the same table's current state, labeled "table".
- AC: Intel macOS: nominal frequency, SMC CPU voltage where the key exists.
- AC: a core selector picks which core the page shows; "all" shows the range.

### 4.3 MM: board, firmware and memory · P1

**MM-1: Mainboard and firmware.** S · P1
*As a user, I want the system and board vendor and model, chipset, firmware vendor, version and
date, so that I know what to download a BIOS update for.*
- AC: Linux: `/sys/class/dmi/id/{sys_vendor,product_name,board_vendor,board_name,board_version,
  bios_vendor,bios_version,bios_date,chassis_type}`; chipset (the ISA/LPC bridge) from PCI and
  `pci.ids`; serials and UUID only as root, masked unless `--show-serials`.
- AC: macOS: model identifier (`hw.model`), marketing name where IORegistry gives it, board-id,
  system firmware and iBoot version; serial masked by default.
- AC: Linux: Super-I/O chip name from the hwmon driver that bound it (`nct6775`, `it87`).

**MM-2: Memory summary.** S · P1
*As a user, I want total memory, type, channels, configured speed and each slot's module, so that
I can see whether my RAM runs at its rated speed.*
- AC: Linux: udev `MEMORY_DEVICE_*` properties (size, form factor, type, speed, configured speed,
  manufacturer, part number, rank, location) without root; SMBIOS type 17 as root when udev has none.
- AC: channels and dual/quad-channel mode inferred from populated slot locators, labeled "inferred".
- AC: macOS: total size; type and vendor from IORegistry where present (decision 4 covers the
  `system_profiler` fallback); Apple Silicon is shown as "unified, on package".
- AC: a rated-vs-configured warning when modules run below their rated or XMP/EXPO speed.

**MM-3: SPD.** M · P1 (Linux)
*As a user on Linux, I want each module's SPD: size, ranks, manufacturer, part number, date,
JEDEC timings and XMP/EXPO profiles, so that I can read the SPD page as CPU-Z shows it.*
- AC: reads the eeprom the kernel's `ee1004` (DDR4) or `spd5118` (DDR5) driver exposes; never
  touches i2c-dev directly and never writes.
- AC: decodes DDR4 and DDR5 SPD: module type, capacity, ranks, bus width, manufacturer and DRAM
  manufacturer (JEP106 table), part number, serial (masked), manufacture week and year, JEDEC
  timing table (CL, tRCD, tRP, tRAS, tRC at each speed bin), XMP 2.0/3.0 and EXPO profiles.
- AC: CRCs are checked; a bad CRC shows the decoded data with a warning.
- AC: when no SPD driver is bound, `xhw doctor` names the module to load and whether the bus
  needs instantiating, and says the step is the user's to take.
- AC: DDR5 `spd5118` temperatures appear as sensors (MS-2).
- AC: tested on captures of at least one DDR4 and one DDR5 machine.

**MM-4: Live memory controller timings.** L · P3
*As a user, I want the timings the memory controller actually runs, not only the SPD's, so that I
can check a manual overclock.*
- AC: research first: which platforms expose them read-only without a kernel module (AMD SMN, Intel
  MCHBAR); the story is accepted only with a read-only path and root.

### 4.4 MG: graphics · P1

**MG-1: GPU identity.** M · P1
*As a user, I want each GPU's name, vendor, board vendor, device and revision ids, memory size and
type, bus interface and link, driver and VBIOS version, so that the Graphics page is complete.*
- AC: Linux: PCI ids and subsystem (board vendor) through `pci.ids`; VRAM size (amdgpu
  `mem_info_vram_total`, NVML); VBIOS (`vbios_version`, NVML); PCIe current and max link speed
  and width from sysfs; driver from the bound module and its version.
- AC: macOS: IORegistry model, vendor and device id, GPU core count (`gpu-core-count` on Apple
  Silicon); Metal device name, families and recommended working set; discrete AMD GPUs on Intel
  Macs with VRAM.
- AC: integrated and discrete GPUs are both listed; a GPU selector picks one.

**MG-2: GPU sensors.** S · P1
*As a user, I want GPU temperature, hot spot, memory temperature, fan, power, clocks, utilization
and memory use in the sensor tree.*
- AC: comes from xtop's DRM, NVML and IOKit collectors after MZ-1, plus amdgpu hwmon's edge,
  junction and mem temperatures and `pp_dpm_sclk`/`pp_dpm_mclk` current levels.
- AC: runtime-suspended GPUs are reported idle without waking them (as xtop does).

### 4.5 MD: drives, batteries and displays · P1

**MD-1: Drives.** M · P1
*As a user, I want each drive's model, firmware, capacity, interface and link, and its health:
temperature, percentage used, data written, power-on hours and errors.*
- AC: Linux: model, firmware and size from `/sys/block`; NVMe and SATA temperatures from hwmon
  (`nvme`, `drivetemp`) without root; the NVMe SMART / health log as root; `xhw doctor` says which.
- AC: macOS: model, firmware, capacity and medium from IOKit; NVMe SMART through
  `IONVMeSMARTInterface` (verify unprivileged on Apple Silicon internal SSDs, record the result).
- AC: health has a plain verdict (good, worn, failing) with the field that decided it.

**MD-2: Batteries.** S · P1
*As a user with a laptop, I want design and full-charge capacity, wear, cycle count, voltage,
current, power, temperature and charge state.*
- AC: macOS from `AppleSmartBattery`; Linux from `power_supply` (`energy_*` or `charge_*`).
- AC: wear is computed and the inputs are shown; desktops show no battery section.

**MD-3: Displays.** S · P2
*As a user, I want each display's name, resolution, refresh rate and connection.*
- AC: Linux from DRM connectors and EDID; macOS from CoreGraphics and IORegistry.

### 4.6 MS: sensors · P1

**MS-1: The sensor tree.** S · P1
*As a user, I want every sensor grouped by device and then by kind, with Value, Min, Max and
Average, so that I can read the machine at a glance as HWMonitor shows it.*
- AC: devices in a fixed order: system/board, CPU, memory, each GPU, each drive, battery,
  other; kinds in a fixed order within each.
- AC: min and max survive a restart of the app for the same boot (kept in the state folder,
  keyed by `SensorId` and boot id); "reset" clears them.

**MS-2: Linux hwmon and friends.** M · P1
*As a user on Linux, I want every hwmon chip's sensors with their labels, plus thermal zones,
powercap and the GPU and drive sensors.*
- AC: every `/sys/class/hwmon/hwmon*` with `temp*`, `fan*`, `in*`, `curr*`, `power*`, `energy*`,
  `humidity*`, `pwm*` (read only), with `*_label`, `*_min`, `*_max`, `*_crit` and `*_alarm`.
- AC: `k10temp` (Tctl, Tccd*), `coretemp` (package and per core), `zenpower`, `nct6775`,
  `it87`, `asus-ec-sensors`, `amdgpu`, `nvme`, `drivetemp`, `spd5118`, `acpitz` all named
  properly on the fixtures.
- AC: RAPL package, core and DRAM power from powercap energy deltas when readable (root since
  2020); AMD package power where a driver exposes it.
- AC: a chip that disappears (USB device unplugged) marks its sensors gone without errors.

**MS-3: Labels and scaling.** M · P1
*As a user, I want "CPU Vcore" instead of "in0" and voltages with the board's divider applied, so
that Super-I/O readings are usable.*
- AC: `data/sensors/*.toml` holds per-chip, per-board rules: label, ignore, and a compute
  expression (the subset of `sensors3.conf` that uses `@`, + − × ÷ and constants).
- AC: `/etc/sensors3.conf` and `/etc/sensors.d/*` are read and win over the bundled rules.
- AC: the user's `xxmon.toml` wins over both: rename, hide, reorder per `SensorId`.

**MS-4: macOS SMC and IOHID.** M · P1
*As a user on a Mac, I want SMC temperatures, fans (current, min, max, target), voltages,
currents and powers, and IOHID temperature sensors.*
- AC: reuses xtop's read-only SMC and IOHID code after MZ-1; enumerates all SMC keys once and
  keeps those of a known type (`flt `, `sp78`, `fpe2`, `ui8 `/`ui16`/`ui32`).
- AC: `data/smc.toml` names known keys per model family (Intel Macs; Apple Silicon M1–M5);
  unnamed keys are shown under "Other" behind a setting, with their four-character code.
- AC: fans report RPM, minimum, maximum and target; nothing writes to the SMC.

**MS-5: Apple Silicon power and frequency.** M · P1
*As a user on Apple Silicon, I want CPU, GPU, ANE and DRAM power, and cluster frequencies and
residency, without sudo, so that I do not need `powermetrics`.*
- AC: IOReport "Energy Model" channels give per-component energy; power is the delta over the
  sample; "CPU Stats" / "GPU Stats" performance-state residency gives average frequency.
- AC: values agree with `sudo powermetrics` within 5% on a controlled load (recorded in the
  hardware matrix).
- AC: IOReport is loaded dynamically; a macOS release that changes it disables the backend with
  a reason instead of crashing.

**MS-6: Thresholds and alerts.** S · P2
*As a user, I want to set a limit on a sensor and be told when it is crossed, so that I hear
about an overheating drive while doing something else.*
- AC: per-`SensorId` warn and critical limits in `xxmon.toml`, defaulting to the chip's own
  `*_max` and `*_crit`; crossing shows in the tree and sends a desktop notification once per
  episode, with hysteresis.
- AC: `xhw sensors --check` exits non-zero when any sensor is over its limit, for scripts and
  monitoring.

### 4.7 MX: xhw, the command line · P1

**MX-1: `xhw` and the section commands.** M · P1
*As a user, I want `xhw` to print a short summary and `xhw cpu`, `caches`, `board`, `memory`,
`spd`, `gpu`, `drives`, `battery` to print one part in full, so that I can answer "what is in this
machine" over ssh.*
- AC: `xhw` alone prints a summary: OS, model, CPU (cores/threads, clocks), memory (size, type,
  speed, slots), GPUs, drives, battery; one screen at 80 columns.
- AC: each section prints aligned label/value pairs as CPU-Z's pages group them; missing values
  show their reason in dim text; `--explain` adds each value's source.
- AC: `--json` on every command prints the model (MF-2); `--color` and `NO_COLOR` as the suite does.
- AC: exit codes follow suite §5.3; a section with nothing to show is not an error.

**MX-2: `xhw report`.** S · P1
*As a user, I want a full report as text, Markdown, HTML or JSON, so that I can attach it to a bug
report or a forum post.*
- AC: `xhw report [-f txt|md|html|json] [-o FILE]`; HTML is one self-contained file.
- AC: serials, UUIDs and MAC addresses are masked unless `--show-serials`.
- AC: the report has a header with the tool version, date and the capture schema version.

**MX-3: `xhw sensors`.** M · P1
*As a user, I want a sensor table I can print once, watch live, filter and log, so that I get
HWMonitor in a terminal.*
- AC: `xhw sensors` prints the tree once (two samples, so rates and power are real).
- AC: `-w`/`--watch` redraws in place with Value / Min / Max / Avg and a sparkline column, sized
  to the terminal; `q` quits, `r` resets min/max, `/` filters.
- AC: `--kind temp,fan`, `--device gpu0`, `--match REGEX` filter; `--interval 500ms`.
- AC: `--log FILE.csv` writes one row per sample with a column per `SensorId` and a header naming
  them; `--ndjson` streams frames to stdout for other tools.
- AC: `--check` per MS-6.

**MX-4: `xhw doctor`.** S · P1
*As a user, I want to know what xxmon cannot read on this machine and why, so that I can decide
whether to unlock it.*
- AC: lists every `Missing::NeedsPrivilege` and `Unsupported` value grouped by cause, with the
  one command or setting that would unlock it (run as root, load `ee1004`, add the udev rule,
  install the helper), and never runs any of them.

**MX-5: `xhw bench`.** S · P2. The CLI for MK-1.

**MX-6: Man pages and completions.** S · P1
- AC: generated from clap like xq's (`man/xhw.1`, `xhw-sensors.1`, …), checked in, tested.

**MX-7: Other machines.** M · P3
*As a user, I want `xhw --host apollo sensors -w` and xxmon's host menu, so that I can see a
headless box's temperatures from my desk.*
- AC: runs `xhw --ndjson` on the host over ssh through x-hosts; nothing listens on a port.
- AC: shared with XTOP-H1's remote sampler rather than built twice.

### 4.8 MU: xxmon, the desktop app · P1

**MU-1: Window and navigation.** M · P1
*As a user, I want one window with a sidebar of pages, so that every part is a click away.*
- AC: Blackbird window with client-side decorations on Linux and native on macOS; an mkit
  sidebar with Summary, CPU, Caches, Mainboard, Memory, SPD, Graphics, Drives, Battery, Sensors,
  Bench, About; pages with nothing to show (SPD on a Mac, Battery on a desktop) are hidden or
  explain why.
- AC: a toolbar with refresh, copy, save report and settings; keyboard: ⌘/Ctrl-1…9 pages, ⌘/Ctrl-R
  refresh, ⌘/Ctrl-S save report, ⌘/Ctrl-C copies the selected value or row.
- AC: themes are Blackbird's five plus System; xxmon gets its own `theme::Accent` (decision 3).
- AC: the window size, page and theme persist in xxmon's x-config folder.

**MU-2: Identification pages.** M · P1
*As a user, I want each part's page laid out as labeled fields in groups, so that it reads like
CPU-Z without copying it.*
- AC: field grids built with mkit's `property-inspector` and `form-layout`; values are
  selectable; hovering a value shows its source or why it is missing (mkit `tooltip`).
- AC: CPU page: identity, ISA features as wrapped chips, live clocks (MC-5) with core or cluster
  selector (mkit `select`), and the package's temperature and power from the sensor tree.
- AC: Memory and SPD pages: one column per slot or a slot selector; timing tables with mkit
  `data-table`.
- AC: every page renders from a replay capture in a GPUI test.

**MU-3: Sensors page.** M · P1
*As a user, I want the sensor tree with Value, Min, Max and Average and a small graph per row, so
that I get HWMonitor in a window.*
- AC: mkit `tree` + `data-table` (or `virtual-list` if a machine has hundreds of sensors), columns
  resizable and sortable, devices collapsible, state remembered.
- AC: a sparkline column drawn by a Blackbird `Sparkline` widget (MU-6).
- AC: selecting a sensor opens a graph pane below (mkit `split-pane`) with the history, its
  limits and its min/max/avg; several sensors can be overlaid when they share a unit.
- AC: context menu (mkit `context-menu`): rename, hide, set limits, pin, copy, reset min/max.
- AC: the page redraws only when a frame arrives; with 200 sensors at 1 s the app stays under 2%
  of one core on the reference machines.

**MU-4: Summary page.** S · P1
*As a user, I want one page that says what this machine is and how it is doing, so that opening
the app answers the common question at once.*
- AC: the inventory summary of `xhw` beside a small set of live tiles: CPU package temperature
  and power, GPU temperature and load, memory used, the hottest drive, battery.

**MU-5: Save, copy and log.** S · P1
- AC: Save report writes MX-2's formats through the file chooser; Copy puts the current page as
  text on the clipboard; "Log to file" starts MX-3's CSV log from the Sensors page with a visible
  indicator and a stop button.

**MU-6: Charts in Blackbird.** M · P1
*As a developer, I want sparkline and line-chart widgets in the suite's GUI kit, so that xxmon
does not keep its own and xxbackup or xxdu can use them.*
- AC: `blackbird::widgets::{Sparkline, LineChart}`: fixed or auto range with slow decay, time
  axis from real timestamps, threshold lines, theme colors; tested with GPUI test-support.
- AC: if mkit gains a chart component first, use it and drop these (BLACKBIRD's rule: no app
  keeps a private copy of a kit component).

**MU-7: Menu bar and tray.** M · P2
*As a user, I want chosen sensors in the macOS menu bar or the Linux tray, so that I can watch CPU
temperature without the window open.*
- AC: pinned sensors (MU-3) show in a macOS status item and a Linux StatusNotifierItem; clicking
  opens the window; the app can run with no window open.

**MU-8: Compact window.** S · P2
- AC: a small always-on-top window with the pinned sensors, for a second monitor.

### 4.9 MK: bench · P2

**MK-1: A CPU benchmark.** M · P2
*As a user, I want a quick single-thread and multi-thread score, so that I can compare machines
and check that a new cooler or BIOS setting changed nothing.*
- AC: an original workload in `xm-core` (integer, floating point and memory-bound kernels), not a
  copy of any other tool's; versioned, so scores are only compared within a version.
- AC: single and multi-thread runs of fixed duration; scores, the clock and the temperature during
  the run are shown; on hybrid CPUs, a run pinned to each core type where the OS allows.
- AC: reference scores from the fixture machines ship in `data/bench.toml`; results are saved
  locally and can be compared; nothing is uploaded.

**MK-2: Stress.** S · P3
- AC: an all-core load for a set time, with the Sensors page beside it and a stop button,
  stopping on any critical limit (MS-6).

### 4.10 MP: privileges · P1 then P2

**MP-1: Unprivileged first, root optional.** S · P1
*As a user, I want xxmon to work fully as my user and to show more when I choose to run `sudo xhw`,
so that I never have to run a GUI as root.*
- AC: every reader declares whether it needs root; the list is in `xhw doctor` and the README.
- AC: `sudo xhw …` reads root-only sources (SMBIOS, serials, RAPL, APERF/MPERF through
  `/dev/cpu/*/msr` read-only, NVMe SMART) and nothing else changes.
- AC: `xxmon` refuses to start as root and says why.

**MP-2: A read-only helper for the app.** L · P2
*As a user of xxmon on Linux, I want the root-only values in the window without running it as
root, so that the SPD, SMBIOS and power data are there too.*
- AC: `xm-helper`, a small binary with a fixed set of read requests (named files from an
  allowlist, MSR reads of an allowlisted set, NVMe get-log-page), no arguments that name paths
  or registers freely, and no writes.
- AC: started on demand through polkit (`pkexec`) with an action file, or installed as a
  socket-activated systemd unit; the user picks in Settings and can remove it.
- AC: alternative documented: udev rules that make specific sysfs files group-readable.
- AC: macOS: not needed in v1 (SMC, IOReport and IOHID are readable by a user); revisit only if a
  story needs it.
- AC: a security review of the helper before it ships.

### 4.11 MR: quality and release · P1

**MR-1: Hardware matrix.** S · P1, ongoing
*As a maintainer, I want a table of the machines each backend was checked on, so that the README
is honest about what is verified.*
- AC: `docs/hardware.md`: machine, OS and kernel, which sections and sensors were checked against
  a reference tool (`lscpu`, `dmidecode`, `decode-dimms`, `sensors`, `powermetrics`, `smartctl`,
  `nvidia-smi`), and known gaps. Every capture in `fixtures/` has a row.
- AC: unverified readings are labeled as such in the README's support table (xtop's practice).

**MR-2: Performance budget.** S · P1
- AC: a test fails if inventory on a fixture takes over 300 ms (slow sources excluded and cached)
  or one sensor sample over 20 ms of CPU; the app's idle CPU is measured on the reference
  machines and recorded.

**MR-3: Packaging.** M · P1
- AC: macOS: an `.app` bundle with icon and Info.plist, universal (arm64 + x86-64), signed and
  notarized when the owner has the certificate; `xhw` in the release tarball and Homebrew.
- AC: Linux: `.desktop` file and AppStream metainfo, release tarballs, and an AUR package;
  Flatpak only after checking what its sandbox lets through of `/sys` (decision 6).

**MR-4: Accessibility.** S · P1
- AC: every value is reachable by keyboard; labels and units read sensibly to a screen reader
  where GPUI supports it; nothing is told by color alone (limits also show an icon).

### 4.12 MW: Windows · v2 · P2

Windows is the platform CPU-Z and HWMonitor come from, and the hardest one to read without a
driver. v2 starts with what a user can read and adds a driver only after decision 7.

**MW-0: GPUI and the workspace on Windows.** M · P2
- AC: check that the pinned `gpui-pre` builds and runs a Blackbird window on Windows 11 (x86-64,
  then arm64); if not, record what is missing and stop here.
- AC: CI builds `xm-core` and `xhw` on Windows.

**MW-1: Identification without a driver.** L · P2
- AC: CPUID directly; topology and caches from `GetLogicalProcessorInformationEx`; SMBIOS from
  `GetSystemFirmwareTable('RSMB')` (board, BIOS, type 17 memory modules); GPUs from DXGI and the
  registry; drives from `IOCTL_STORAGE_QUERY_PROPERTY`; battery from the battery IOCTLs; CIM/WMI
  only where nothing else has the field.

**MW-2: Sensors without a driver.** M · P2
- AC: NVML and AMD's ADLX for GPUs, D3DKMT for GPU load, battery sensors, drive temperatures
  where `StorageDeviceTemperatureProperty` is readable, ACPI thermal zones; Super-I/O, CPU
  temperature and MSR values show `NeedsPrivilege` with a reason.

**MW-3: Sensors with a driver.** L · P3
- AC: only after decision 7. The candidates: PawnIO (signed, module-based, used by
  LibreHardwareMonitor), or reading LibreHardwareMonitor's data when it is running. Never
  WinRing0 (on the Microsoft vulnerable driver blocklist).

**MW-4: Windows packaging.** S · P2
- AC: MSI or MSIX, winget manifest; signed when the owner has a certificate.

### 4.13 MZ: the suite · P0 then P1

**MZ-1: One set of collectors for xtop and xxmon.** M · P0 (root plan: GUI-7)
*As a maintainer, I want xtop's GPU, sensor and battery collectors to live in `xm-core`, so that a
fix to an SMC key or an NVML call lands in both tools.*
- AC: xtop's `macos_sensors.rs`, `nvml.rs`, `drm.rs`, `intel_pmu.rs` and the battery and
  frequency parts of `linux.rs` / `macos.rs` move into `xm-core` behind the `Source` trait (MF-3),
  with their tests; xtop depends on `xm-core` and its own tests still pass unchanged.
- AC: xtop keeps its process, memory, disk and network collection; only the shared parts move.
- AC: xdis's per-machine sampling (`xdis/crates/xdis/src/host.rs`) is compared, and where it
  reads the same sensors, it moves to `xm-core` too or a story says why not.

**MZ-2: The suite plan.** S · P0. Done (2026-12-10).
- AC: the root `plan.md` lists xxmon in §0, §4.2 and E8, and MZ-1 as a cross-project story there
  (suite rule: work that crosses projects is written in the root plan, not in both).
  - Done: §0 map, §3.3 layout (`xm-core`, `xhw`, `xxmon`), §4.2, E8 as GUI-7, E9, §7 and the
    decision log.

**MZ-3: xtop sensor panel.** S · P3
- AC: xtop can show a compact sensor panel from `xm-core`'s tree, with the same names and limits.

---

## 5. Pages and commands at a glance

| xxmon page | xhw | Shows |
|---|---|---|
| Summary | `xhw` | What the machine is, and five live tiles |
| CPU | `xhw cpu` | Identity, codename, ISA, clocks, voltage, package temperature and power |
| Caches | `xhw caches` | Every level, size, ways, line, sharing |
| Mainboard | `xhw board` | System, board, chipset, Super-I/O, firmware |
| Memory | `xhw memory` | Size, type, channels, speed, slots |
| SPD | `xhw spd` | Per module: identity, JEDEC timings, XMP/EXPO |
| Graphics | `xhw gpu` | Per GPU: identity, memory, link, driver, VBIOS |
| Drives | `xhw drives` | Per drive: identity, health, SMART |
| Battery | `xhw battery` | Capacity, wear, cycles, live power |
| Sensors | `xhw sensors [-w]` | The tree, Value / Min / Max / Avg, graphs, logging |
| Bench | `xhw bench` | Single and multi-thread scores |
| — | `xhw report`, `doctor`, `capture` | Reports, what is locked, fixtures |

---

## 6. Order of work

| Milestone | Stories | Exit criteria |
|---|---|---|
| **M0: Foundation** ← current (Intel capture pending) | MF-1..4, MZ-1, MZ-2 (done) | `xm-core` builds with replay; xtop runs on the moved collectors with its tests green; three fixtures captured. |
| M1: Inventory on the command line | MC-1, MC-2, MC-4, MM-1, MM-2, MG-1, MD-1, MD-2, MX-1, MX-2, MX-4, MX-6 | `xhw report` on all three reference machines agrees with the reference tools (MR-1). |
| M2: Sensors on the command line | MS-1..5, MG-2, MC-5, MX-3, MP-1 | `xhw sensors -w` on all three; Apple Silicon power within 5% of `powermetrics`. |
| M3: xxmon | MU-1..6, MR-4 | Every page from live data and from each fixture; idle CPU within budget. |
| M4: SPD and 1.0 | MM-3, MR-1..3, MS-6 | Signed macOS app, Linux packages, verified matrix; **v1.0**. |
| M5: After 1.0 | MK-1, MX-5, MU-7, MU-8, MP-2, MD-3, MC-3 | — |
| **v2: Windows** | MW-0..2, MW-4, then MW-3 after decision 7 | xhw and xxmon on Windows 11 without a driver. |
| Someday | MM-4, MK-2, MX-7, MZ-3 | — |

M1 and M2 can overlap once MF-2 and MF-3 land: inventory and sensors share no code above the model.

---

## 7. Non-goals

- Writing to hardware of any kind: fan curves, voltages, clocks, SPD, firmware. (Fan control may
  be a separate tool one day; it does not belong in a read-only monitor.)
- Online validation, score upload or telemetry.
- A kernel module or kext of our own on Linux or macOS.
- CPU-Z's or HWMonitor's exact layouts, vendor logos or benchmark algorithm.
- Process monitoring: that is xtop.

---

## 8. Decisions to make

1. **The CLI's name.** `xhw` follows suite §2.1 (`x` + 1–4 letters); it needs the package-index
   check (MF-1). **Checked 2026-12-10: retain `xhw`.**
   [Arch exact-name API](https://archlinux.org/packages/search/json/?name=xhw): HTTP 200,
   zero results; [Debian name search](https://packages.debian.org/search?keywords=xhw&searchon=names&suite=all&section=all):
   HTTP 200, no results; [Homebrew formula API](https://formulae.brew.sh/api/formula/xhw.json):
   HTTP 404. This checks those indexes, not every third-party repository. Fallback: `xhwi`. A subcommand of `xxmon` is ruled out: `cli/` may not depend
   on GPUI.
2. **Engine crate name and owner.** **Resolved 2026-12-10:** `xm-core`, owned by xxmon and used by xtop (as `xx-du` is used
   by xdu). Retain ownership here as specified in §3.1 instead of introducing `crates/engine/x-hw`.
3. **xxmon's accent.** Blackbird has amber (xxplorer), red (xxtract) and indigo (xxbackup).
   Proposal: teal or green, checked against WCAG AA on all five themes by Blackbird's test.
4. **Subprocesses on macOS.** Memory type and vendor are easiest from `system_profiler
   SPMemoryDataType -json`, which is slow (around a second) and a subprocess. xtop's rule is no
   subprocesses. Proposal: IORegistry first, `system_profiler` once, in the background, cached.
5. **Data tables' upkeep.** CPU codenames, Apple chips, JEP106 and SMC keys go stale. Proposal:
   TOML in `xm-core/data`, compiled in, with a test that every fixture's CPU is named; `pci.ids`
   is read from the system on Linux, with a trimmed bundled copy (license: BSD-3 option) only for
   GPUs and chipsets.
6. **Flatpak.** The sandbox exposes much of `/sys` read-only but not `/dev/cpu/*/msr` or the udev
   database; decide after a test build whether a Flatpak is worth shipping.
7. **Windows sensors driver (v2).** PawnIO, LibreHardwareMonitor interop, or no driver at all.
   Decide at the start of v2 with a security review.

## 9. Decision log

| Date | Decision |
|---|---|
| 2026-12-10 | xxmon is a GPUI + mkit (Blackbird) desktop app with a separate CLI, `xhw`, over one engine. |
| 2026-12-10 | v1 is macOS and Linux; Windows is v2. |
| 2026-12-10 | Read-only and unprivileged by default; the GUI never runs as root. |
| 2026-12-10 | Retain `xhw` after Arch/Debian/Homebrew index checks; `xm-core` remains owned here and shared with xtop. |

## 10. Implementation progress

Updated 2026-12-10. M0 remains current until its exit criteria are verified.

- **MF-1 — done:** four workspace members; scoped `just build`, `just test`, `just check`
  pass. CI project picker, Linux x86-64 job, macOS arm64 job (including xtop regression tests)
  and transitive headless dependency guard are configured. CI itself has not been dispatched
  from this workspace. Name-check evidence is in §8.
- **MF-2 — done:** sourced inventory and sensor model, typed quantities, shared formatting
  and checked-in schema-1 JSON snapshot with round-trip coverage. Rich inventory is M1.
- **MF-3 — implementation done; reference capture 2/3:** allowlisted recording, stable-token
  redaction, bounded single-member tar.zst loading, cross-platform replay, minimal CLI and
  replay-capable desktop shell. M1/M2 will add raw IORegistry/IOReport and richer readers;
  unsupported live request kinds already return explicit missing reasons. The required
  Intel Mac fixture is pending because the owner confirmed that machine is offline.
- **MF-4 — done:** separate bounded backend workers and deadlines; session min/max/mean,
  reset and bounded timestamped history. Tests cover stale/gap exclusion, history bounds,
  reset, slow-backend isolation and shutdown that interrupts a long backend budget. Late
  responses cannot be accepted as fresh samples.
- **MZ-1 — implemented and tested on both available platforms:** moved macOS GPU, SMC/IOHID,
  battery and nominal-frequency readers; Linux DRM GPU, NVML, Intel PMU, battery/frequency/
  CPU-temperature helpers and shared counter math. Original collector assertions moved
  with the code. xtop retains its process-scanning DRM adapter over shared decoding/rates,
  plus memory/disk/network/process collection. xdis's differing temperature policy and
  fake-root tests are preserved under the explicit suite follow-up GUI-8.
- **Reference hardware:** local M1 Max and owner's Linux Ryzen 7950X with RX 9070 / Radeon
  610M have anonymized captures and golden reports in `fixtures/`. Both report goldens and
  three sensor frames replay on either OS in tests. The Linux capture has 188 distinct
  reads and three MAC-text redactions; CPU identity agrees with `lscpu`, and checked hwmon
  temperatures agree with `sensors` within 1 °C between sequential reads. Details and
  limitations are in `docs/hardware.md`. No Intel fixture has been invented.
- **Validation:** all four xxmon crates build, test and pass fmt/clippy with warnings denied
  on macOS arm64 through the actual just recipes. Full xtop suites pass on macOS and Linux
  x86-64; Linux engine/CLI tests and strict clippy pass. Linux arm64 compilation also checked.
  Dependency guard and project-picker inspection pass. The desktop stayed running during a
  two-second replay startup smoke check; full GUI behavior is M3. CI uses `macos-15`
  ([GitHub runner documentation](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)).
- **Next required input:** when the Intel Mac is back online, supply its SSH alias or run
  the capture instructions in `docs/hardware.md`. M0 stays current until that third fixture
  and reference check land; M1–M5/v2 remain unstarted.

Shared xdis follow-up: [suite GUI-8](https://github.com/s4njee/xcaliburv2/blob/main/plan.md), after M2.
