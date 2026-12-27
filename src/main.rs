mod cmd;

use clap::Parser;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

/// Learn Git's storage format using a separate .cogit directory.
#[derive(Parser)]
#[command(
    name = "cogit",
    version,
    after_help = "Only listed commands are currently implemented. See README.md for planned features."
)]
enum Command {
    /// Initialize or repair .cogit in the current directory.
    Init,
    /// Print the Git blob ID of a UTF-8 file without storing it.
    HashObject { file: PathBuf },
}

fn run(command: Command) -> io::Result<()> {
    let output = match command {
        Command::Init => cmd::init::init()?,
        Command::HashObject { file } => cmd::hash_object::hash_object(&file)?,
    };
    writeln!(io::stdout().lock(), "{output}")
}

fn main() -> ExitCode {
    match run(Command::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cogit: {error}");
            ExitCode::FAILURE
        }
    }
}
