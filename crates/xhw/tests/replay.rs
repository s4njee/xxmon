use std::process::Command;
#[test]
fn cli_reports_match_both_cross_platform_capture_goldens() {
    for machine in ["apple-silicon-local", "linux-amd"] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(machine);
        let output = Command::new(env!("CARGO_BIN_EXE_xhw"))
            .env("XM_REPLAY", root.join("machine.tar.zst"))
            .args(["report", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.stdout,
            std::fs::read(root.join("report.json")).unwrap()
        );
    }
}
