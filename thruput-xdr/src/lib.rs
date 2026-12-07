//! Protocol types and binary XDR serialization.
//!
//! The optional `serde` feature exposes the raw protocol representation,
//! including hex fixed-size byte arrays. Public APIs and saved identifier
//! formats need explicit boundary adapters. Identifier diagnostics and the
//! allocation-free [`base58`] helpers do not change Serde or XDR encoding.

#![no_std]
#![allow(non_snake_case)]
#![allow(unused_imports)]

#[cfg(any(test, feature = "std"))]
extern crate std;

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(not(feature = "xdrs"))]
pub use xdr_common::*;

mod protocol_version;
pub use protocol_version::PROTOCOL_VERSION;

#[cfg(feature = "xdrs")]
mod const_size_guard;

pub mod base58;
pub mod hex;
use hex::*;

/// Core type definitions for the Thruput protocol.
#[doc = include_str!("../docs/types.md")]
#[rustfmt::skip]
pub mod types;
use types::*;

#[doc(hidden)]
pub mod impls;
use impls::*;

// `Copy` for the newtypes over a single integer.
mod copy;

// Arithmetic on `TimePoint`, `TimeSpan` and `BlockHeight`, and the `Debug`
// forms of the time types; the methods surface on the types themselves.
mod time;

/// Contract deployment, execution, and interface management.
#[doc = include_str!("../docs/contract.md")]
#[rustfmt::skip]
pub mod contract;
use contract::*;

#[rustfmt::skip]
pub mod precompiles;
use precompiles::*;

#[rustfmt::skip]
pub mod genesis;
use genesis::*;

/// [`ContractAddress`] constants for the addresses reserved at genesis.
pub mod genesis_addresses;

#[rustfmt::skip]
pub mod retrocausal_queue;
use retrocausal_queue::*;

/// Syscall error codes returned by system calls.
#[rustfmt::skip]
pub mod syscall_error;
use syscall_error::*;

#[rustfmt::skip]
pub mod storage_cost;
use storage_cost::*;

/// Consensus-critical execution parameters and the configuration hash preimage.
#[rustfmt::skip]
pub mod network_config;
use network_config::*;

/// Transaction construction, signing, and parallel execution with nondeterministic replay.
#[doc = include_str!("../docs/transaction.md")]
#[rustfmt::skip]
pub mod transaction;
use transaction::*;

/// Event emission, indexing, and storage for contract-emitted logs.
#[doc = include_str!("../docs/event.md")]
#[rustfmt::skip]
pub mod event;
use event::*;

#[rustfmt::skip]
pub mod standard_asset_events;
use standard_asset_events::*;

/// Transaction authorization claims and signature verification.
#[doc = include_str!("../docs/auth_claim.md")]
#[rustfmt::skip]
pub mod auth_claim;
use auth_claim::*;

#[rustfmt::skip]
pub mod exec_result;
use exec_result::*;

/// Address authorization configuration and multi-signature management.
#[doc = include_str!("../docs/address_auth.md")]
#[rustfmt::skip]
pub mod address_auth;
use address_auth::*;

#[rustfmt::skip]
mod syscall_numbers;
pub use syscall_numbers::*;

pub mod syserr;
use syserr::*;

/// Generated system call bindings. Syscall numbers are [`SyscallNo`].
#[cfg(feature = "syscalls")]
pub mod syscalls;

#[doc = include_str!("../docs/storage_item.md")]
#[rustfmt::skip]
pub mod storage_item;
use storage_item::*;

/// Outbound messages for consumers that verify this chain as a light client.
#[rustfmt::skip]
pub mod outbound_queue;
use outbound_queue::*;

/// Proposal header commitments to executed block state.
#[rustfmt::skip]
pub mod header;
use header::*;

#[rustfmt::skip]
pub mod validator;
use validator::*;

#[rustfmt::skip]
pub mod network;
use network::*;

/// Shape-digest introduction shared by the gateway-facing programs.
#[rustfmt::skip]
pub mod shape_intro;
use shape_intro::*;

/// Shape digests of the protocol's RPC procedures.
#[rustfmt::skip]
pub mod program_digests;

#[rustfmt::skip]
pub mod invoke_flag;
use invoke_flag::*;

#[rustfmt::skip]
pub mod invoke_args;
use invoke_args::*;

#[rustfmt::skip]
pub mod auth_token;
use auth_token::*;

#[rustfmt::skip]
pub mod view;
use view::*;

#[rustfmt::skip]
pub mod preimage;
use preimage::*;
