use clap::{Parser, Subcommand};
use processfile::config::{self, Snapshot, WorkingCopy};
use std::process::ExitCode;

/// Development Process as Code
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the process definition of the project in the current directory
    Validate {
        /// Check the files as they are on disk, instead of those that are committed at the target
        #[arg(long)]
        worktree: bool,
        /// Print the resolved definition with all defaults
        #[arg(long)]
        json: bool,
    },
}

/// A usage or configuration error. Internal errors have code 1, like a panic.
const INVALID: u8 = 2;

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Validate { worktree, json } => validate(worktree, json),
    }
}

fn validate(worktree: bool, json: bool) -> ExitCode {
    if !worktree {
        eprintln!(
            "Reading the target branch is not possible yet. Use --worktree to check the files on disk."
        );
        return ExitCode::from(INVALID);
    }
    let resolved = Snapshot::resolve(&WorkingCopy(".".into())).and_then(|snapshot| {
        let config = snapshot.config().map_err(|problem| vec![problem])?;
        Ok((snapshot, config))
    });
    match resolved {
        Ok((snapshot, config)) if json => {
            let files: Vec<_> = snapshot.files().keys().collect();
            let output = serde_json::json!({
                "snapshot": snapshot.id(),
                "files": files,
                "process": config,
            });
            println!("{output:#}");
            ExitCode::SUCCESS
        }
        Ok((snapshot, _)) => {
            println!("{} is valid.", config::FILE);
            println!("Snapshot: {}", snapshot.id().as_str());
            ExitCode::SUCCESS
        }
        Err(problems) => {
            for problem in &problems {
                eprintln!("{problem}");
            }
            eprintln!("{} is not valid.", config::FILE);
            ExitCode::from(INVALID)
        }
    }
}
