// rustc and clippy did not lint this code while a proc macro generated it,
// and these lints fire on it now that it is source: the constants take the
// syscall spec's names (`kSHA256`), and a syscall's experimental flag is a
// one-arm match.
#![allow(non_upper_case_globals)]
#![allow(clippy::match_like_matches_macro)]

// Generated from syscalls.yaml by thruput-xdr-syscall-gen, which
// scripts/generate.sh runs.
include!("syscall_numbers_generated.rs");

impl From<i32> for SyscallNo {
    fn from(value: i32) -> Self {
        Self(value as u32)
    }
}
