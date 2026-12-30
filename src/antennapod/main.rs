//! Converts between AntennaPod's database exports and Audiphony's folder.

use std::{path::Path, process::ExitCode};

const USAGE: &str = "Usage:
  audiphony-antennapod import <AntennaPodBackup.db> <audiphony folder>
  audiphony-antennapod export <audiphony folder> <new backup.db>

Audiphony keeps its data in ~/.local/share/audiphony on Linux. Close it first.
Importing into a folder that has podcasts already adds to them.";

fn main() -> ExitCode {
    env_logger::init();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["import", backup, folder] => {
            audiphony::antennapod::import_to(Path::new(backup), Path::new(folder))
        }
        ["export", folder, backup] => {
            audiphony::antennapod::export_from(Path::new(folder), Path::new(backup))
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
