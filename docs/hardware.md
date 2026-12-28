# Hardware verification

Only tested readings are listed as verified. A replay test checks reproducibility; it does not
establish the accuracy of an unverified live sensor. No serial numbers or host/user names belong
in this table or the checked-in captures.

| Machine | OS/kernel | Capture | Verification | Gaps |
|---|---|---|---|---|
| MacBookPro18,2, Apple M1 Max, 10 cores, 64 GiB | macOS, Darwin 25.6.0, arm64 | `fixtures/apple-silicon-local/machine.tar.zst` | Model, CPU name, physical/logical count and memory match direct `sysctl`; replay report matches golden JSON | Temperature, GPU utilization and battery charge replay correctly but have not been compared with an independent reference tool; power/frequencies, full inventory and SPD are not implemented |
| Ryzen 9 7950X, MSI PRO B650-VC WIFI, RX 9070 and Radeon 610M | Linux 7.3.7-2-cachyos, x86-64 | `fixtures/linux-amd/machine.tar.zst` | CPU name/vendor match `lscpu -J`; both GPU models discovered; hwmon CPU/GPU/NVMe/DDR5 temperatures agree with `sensors -j` within 1 °C between sequential readings; 188 distinct reads, three MAC-text redactions; golden report replays on macOS | Full identity, SPD decoding, GPU power/clock accuracy, root-only data and long-term performance remain unverified |
| Intel Mac | Unavailable (owner confirmed offline 2026-12-10) | Pending | None | Needs capture and reference check when available |

To capture an additional machine, build the headless crates, then run without root:

```sh
cargo build -p xhw
cargo run -p xhw -- capture -o machine.tar.zst
XM_REPLAY=machine.tar.zst cargo run -p xhw -- report --json > report.json
```

Use a new output path; capture refuses overwrites. Check the reported redaction counts and add
the anonymized archive and golden report under `fixtures/<machine>/`. Record the OS/kernel,
reference commands and which values agree here. `sysctl` is available for basic Mac identity;
Linux reference commands include `lscpu` and `sensors`. Deeper SMBIOS/SPD/SMART and Apple power
comparisons are deferred with their readers. Do not run root tools simply to fill this table.

Validation on the Linux reference machine used Rust 1.100.1 in an isolated temporary source
snapshot, with the suite's locked dependency versions. `xm-core`, `xhw` and the full xtop test
suite passed. Linux engine/CLI clippy passed with warnings denied. The Linux arm64 cross-check
only checks Rust compilation using the local zstd headers; native x86-64 tests provide the
actual Linux runtime verification.

The Intel macOS engine/CLI/xtop code also passes an `x86_64-apple-darwin` compile check
on the Apple Silicon development machine. This does not replace the missing physical Intel
Mac capture or verify its sensors. The four-crate macOS build/test/check recipes were run
with just 1.59.0 installed under a temporary tool directory.
