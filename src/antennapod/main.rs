//! Converts between AntennaPod's database exports and Podmaster's folder.

use std::{path::Path, process::ExitCode};

const USAGE: &str = "Usage:
  podmaster-antennapod import <AntennaPodBackup.db> <podmaster folder>
  podmaster-antennapod export <podmaster folder> <new backup.db>

Podmaster keeps its data in ~/.local/share/podmaster on Linux. Close it first.
Importing into a folder that has podcasts already adds to them.";

fn main() -> ExitCode {
    env_logger::init();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["import", backup, folder] => {
            podmaster::antennapod::import_to(Path::new(backup), Path::new(folder))
        }
        ["export", folder, backup] => {
            podmaster::antennapod::export_from(Path::new(folder), Path::new(backup))
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(report) => {
            println!("Converted {report}");
            for (title, reason) in &report.left_out {
                println!("  {title}: {reason}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
