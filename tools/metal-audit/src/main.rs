//! Reproduce the bounded Metal interface inventory without a verification dependency.

mod extract;
mod references;
mod report;

use std::{env, fs, path::Path, process::ExitCode};

use serde_json::Value;

fn read_json(path: &str) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("{path}: {error}"))
}

fn write_json(path: &str, value: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    fs::write(path, bytes).map_err(|error| format!("{path}: {error}"))
}

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [command, input, output] if command == "extract" => {
            write_json(output, &extract::extract(Path::new(input))?)
        }
        [command, inventory, root, output] if command == "references" => {
            let value = references::scan(Path::new(root), &read_json(inventory)?)?;
            write_json(output, &value)
        }
        [command, inventory, references, root, output] if command == "report" => report::write(
            Path::new(root),
            &read_json(inventory)?,
            &read_json(references)?,
            Path::new(output),
        ),
        _ => Err("usage: metal-interface-audit extract INPUT_DIR OUTPUT_JSON\n       metal-interface-audit references INVENTORY_JSON SOURCE_ROOT OUTPUT_JSON\n       metal-interface-audit report INVENTORY_JSON REFERENCES_JSON SOURCE_ROOT OUTPUT_DIR".into()),
    }
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
