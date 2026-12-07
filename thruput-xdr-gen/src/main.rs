//! Generates the workspace's Rust modules from the protocol's `.x` files,
//! with the `thruput-xdr-codegen` library at the version in `Cargo.lock`.
//!
//! ```text
//! thruput-xdr-gen [--rust-feature FEATURE]... [--rust-no-feature FEATURE]...
//!     OUT_DIR FILE.x...
//! ```
//!
//! Writes `OUT_DIR/NAME.rs` for each `NAME.x`. `--rust-feature` treats a
//! feature as on, emitting what it gates without a `cfg`;
//! `--rust-no-feature` treats it as off, leaving out what it gates.
//! `scripts/generate.sh` runs this once for each crate and set of options.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use xdr_codegen::diag::{Diagnostic, LineIndex};
use xdr_codegen::rust::Options;

const USAGE: &str = "usage: thruput-xdr-gen [--rust-feature FEATURE]... \
    [--rust-no-feature FEATURE]... OUT_DIR FILE.x...";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            if !message.is_empty() {
                eprintln!("{message}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Fails with a message for `main` to print, or with an empty one when the
/// diagnostics have already been printed.
fn run() -> Result<(), String> {
    let mut options = Options::default();
    let mut paths = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let features = match arg.as_str() {
            "--rust-feature" => &mut options.features_on,
            "--rust-no-feature" => &mut options.features_off,
            _ if arg.starts_with('-') => {
                return Err(format!("unknown option `{arg}`\n{USAGE}"));
            }
            _ => {
                paths.push(PathBuf::from(arg));
                continue;
            }
        };
        let feature = args
            .next()
            .ok_or_else(|| format!("{arg} needs a value\n{USAGE}"))?;
        features.insert(feature);
    }
    if let Some(both) = options
        .features_on
        .intersection(&options.features_off)
        .next()
    {
        return Err(format!("feature `{both}` is both on and off"));
    }
    let Some((out_dir, inputs)) =
        paths.split_first().filter(|(_, i)| !i.is_empty())
    else {
        return Err(USAGE.into());
    };
    for input in inputs {
        generate(input, out_dir, &options)?;
    }
    Ok(())
}

/// Generates `input` into `out_dir`, printing any warnings.
fn generate(
    input: &Path,
    out_dir: &Path,
    options: &Options,
) -> Result<(), String> {
    let file = input.display().to_string();
    let src =
        std::fs::read_to_string(input).map_err(|e| format!("{file}: {e}"))?;
    let lines = LineIndex::new(&src);
    let report = |diags: &[Diagnostic]| {
        for d in diags {
            eprintln!("{}", d.display(&file, &lines));
        }
    };

    let parsed = xdr_codegen::parse(&src).map_err(|diags| {
        report(&diags);
        String::new()
    })?;
    report(&parsed.warnings);
    let code = xdr_codegen::rust::generate(&parsed.spec, options).map_err(
        |diags| {
            report(&diags);
            String::new()
        },
    )?;

    let mut name = input
        .file_stem()
        .ok_or_else(|| format!("{file}: not a file"))?
        .to_os_string();
    name.push(".rs");
    let output = out_dir.join(name);
    std::fs::write(&output, code)
        .map_err(|e| format!("{}: {e}", output.display()))
}
