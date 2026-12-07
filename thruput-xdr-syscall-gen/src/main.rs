//! Writes thruput-xdr's syscall bindings, `syscalls_generated.rs` and
//! `syscall_numbers_generated.rs`, from `syscalls.yaml` and the docs JSON that
//! scripts/generate.sh produces from the protocol submodule. thruput-xdr
//! `include!`s the committed output, so crates that depend on it build no
//! proc macro and no YAML or JSON parser for its syscalls.
//!
//! Usage: thruput-xdr-syscall-gen SYSCALLS_YAML DOCS_JSON DECLS_OUT NUMBERS_OUT

mod syscalls;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<PathBuf> =
        std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [yaml, docs, decls_out, numbers_out] = args.as_slice() else {
        eprintln!(
            "usage: thruput-xdr-syscall-gen SYSCALLS_YAML DOCS_JSON DECLS_OUT NUMBERS_OUT"
        );
        return ExitCode::from(2);
    };

    let generated = syscalls::generate(yaml, docs);
    for (path, text) in [
        (decls_out, &generated.decls),
        (numbers_out, &generated.numbers),
    ] {
        if let Err(e) = std::fs::write(path, text) {
            eprintln!("error: writing {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
