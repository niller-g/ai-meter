mod usage;

use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if arguments.len() == 1 && matches!(arguments[0].as_str(), "--help" | "-h") {
        let _ = writeln!(io::stdout(), "Usage: ai-meter snapshot <claude|codex>");
        return ExitCode::SUCCESS;
    }
    let provider = match arguments.as_slice() {
        [command, provider] if command == "snapshot" => usage::Provider::parse(provider),
        _ => None,
    };
    let Some(provider) = provider else {
        let _ = writeln!(io::stderr(), "Usage: ai-meter snapshot <claude|codex>");
        return ExitCode::from(2);
    };
    let snapshot = usage::snapshot(provider);
    let mut output = io::stdout().lock();
    if serde_json::to_writer(&mut output, &snapshot).is_err() || writeln!(output).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
