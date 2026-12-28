use clap::{Parser, Subcommand};
use std::{path::PathBuf, sync::Arc};
use xm_core::{
    capture::{Bundle, Recording, Replay},
    model::Inventory,
    platform::basic::Basic,
    sampler::Backend,
    source::{Live, Source},
};
#[derive(Parser)]
#[command(
    version,
    about = "Read-only hardware inventory and sensors (foundation preview)"
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Subcommand)]
enum Command {
    Report,
    Sensors,
    Capture {
        #[arg(short, long)]
        output: PathBuf,
    },
}
fn main() -> std::process::ExitCode {
    match run(Cli::parse()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xhw: {e}");
            std::process::ExitCode::from(x_term::exit::IO_ERR as u8)
        }
    }
}
fn run(cli: Cli) -> Result<(), String> {
    let source: Arc<dyn Source> = match std::env::var_os("XM_REPLAY") {
        Some(p) => Arc::new(Replay::new(Bundle::load(std::path::Path::new(&p))?)),
        None => Arc::new(Live),
    };
    match cli.command {
        Some(Command::Capture { output }) => {
            if std::env::var_os("XM_REPLAY").is_some() {
                return Err("capture requires live sources; unset XM_REPLAY".into());
            }
            let recording = Arc::new(Recording::new(source));
            let _ = xm_core::inventory::collect(recording.as_ref());
            let mut sensors = Basic::new(recording.clone());
            for n in 0..3 {
                let _ = sensors.sample()?;
                if n < 2 {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
            let bundle = recording.bundle();
            bundle.save(&output)?;
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string(&serde_json::json!({"schema":xm_core::model::SCHEMA,"reads":bundle.entries.len(),"removed":bundle.removed})).map_err(|e| e.to_string())?
                );
            } else {
                println!(
                    "Saved {} ({} distinct reads). Removed: {:?}. Hostnames, usernames and process lists are excluded by the read allowlist.",
                    output.display(),
                    bundle.entries.len(),
                    bundle.removed
                );
            }
        }
        Some(Command::Sensors) => {
            let mut sensors = Basic::new(source);
            let mut tree = sensors.sample()?;
            let mut tracker = xm_core::sampler::Tracker::new(std::time::Duration::from_secs(1))?;
            tracker.apply(&mut tree, 0);
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&xm_core::model::SensorFrame {
                        schema: 1,
                        elapsed_ms: 0,
                        tree,
                        errors: Default::default()
                    })
                    .map_err(|e| e.to_string())?
                );
            } else {
                for s in tree.sensors() {
                    println!(
                        "{}  {}",
                        s.label,
                        match &s.value {
                            xm_core::model::Value::Known { value, .. } => value.format(false, true),
                            xm_core::model::Value::Missing { missing } => missing.to_string(),
                        }
                    );
                }
            }
        }
        _ => {
            let inventory = xm_core::inventory::collect(source.as_ref());
            if cli.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&inventory).map_err(|e| e.to_string())?
                );
            } else {
                println!("{}", report_text(&inventory));
            }
        }
    }
    Ok(())
}
fn report_text(inventory: &Inventory) -> String {
    let mut rows = vec![format!(
        "xhw {} · schema {} · foundation preview",
        env!("CARGO_PKG_VERSION"),
        inventory.schema
    )];
    for (k, v) in &inventory.board.fields {
        rows.push(format!("{k:16} {}", show(v)));
    }
    for cpu in &inventory.cpus {
        rows.push(format!("CPU              {}", show(&cpu.name)));
    }
    rows.push(format!(
        "Memory           {}",
        inventory
            .memory
            .total
            .get()
            .map(|v| xm_core::units::Quantity::from(*v).format(false, true))
            .unwrap_or_else(|| "not supported yet".into())
    ));
    rows.join("\n")
}
fn show<T: std::fmt::Display>(value: &xm_core::model::Value<T>) -> String {
    match value {
        xm_core::model::Value::Known { value, .. } => value.to_string(),
        xm_core::model::Value::Missing { missing } => missing.to_string(),
    }
}
