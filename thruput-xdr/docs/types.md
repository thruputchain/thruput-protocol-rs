# Types Module

This module contains the core type definitions for the Thruput protocol, including cryptographic primitives, storage types, and fundamental protocol constants.

## Overview

The `types` module provides the foundational types used throughout the Thruput protocol. These types are generated from the XDR specification in `protocol/types.x` and include:

- **Cryptographic types**: Ed25519 and ML-DSA-65 keys and signatures
- **Storage types**: Contract addresses, storage keys, and hashes
- **Protocol primitives**: Time points, gas amounts, block heights

## Contract Addresses

Contract code written with `thruput-sdk` should hold the address of a
contract it calls as `thruput_sdk::Address<C>`. That type names the generated
client, or tuple of clients, used to call the contract, so the interface is
stated once, at the declaration.

If you really need an address untyped, [`ContractAddress`] is the bare
32 bytes: for an address that is never called, such as an owner or a
recipient, for one whose interface is not known, and for code outside a
contract. The two encode identically.

## Time and Height Arithmetic

A [`TimePoint`] is a moment of Unix time, and a [`TimeSpan`] is the length of
time between two of them. Both count in nanoseconds. A [`BlockHeight`]
counts blocks: the height of a block is the number of blocks before it, so
the chain's first block is at height zero. All three are `Copy`.

Build and read them through the functions described here: each names the
unit of the number it takes or returns, or does not depend on the unit. The
conversions the generated wrapper also has (`new`, `From`, `into_inner`,
`Deref` and `DerefMut`) take and return a bare count of the unit; do not
use them, as a later release removes them from these three types.

```
use thruput_xdr::types::{BlockHeight, TimePoint, TimeSpan};

let now = TimePoint::UNIX_EPOCH + TimeSpan::from_secs(1_700_000_000);
let deadline = now + TimeSpan::from_days(7);
assert!(now < deadline);
assert_eq!(deadline - now, TimeSpan::from_hours(7 * 24));
assert_eq!(now.duration_since(deadline), TimeSpan::ZERO);
assert_eq!(now.checked_duration_since(deadline), None);
assert_eq!(format!("{now:?}"), "TimePoint(2023-11-14T22:13:20Z)");
assert_eq!(format!("{:?}", deadline - now), "TimeSpan(604800s)");

let height = BlockHeight::ZERO + 1_000;
let expiry = height + 100;
assert_eq!(expiry - height, 100);
```

### Spans

Build a `TimeSpan` with [`TimeSpan::from_secs`] and its siblings, from
[`TimeSpan::from_nanos`] to [`TimeSpan::from_days`]; all are `const`. Read
one back with [`TimeSpan::as_secs`], [`TimeSpan::as_millis`],
[`TimeSpan::as_micros`] or [`TimeSpan::as_nanos`], each rounding down to
whole units. [`TimeSpan::from_duration`] and `Duration::from` convert from
and to [`core::time::Duration`]. [`TimeSpan::ZERO`] and [`TimeSpan::MAX`]
are the shortest and the longest.

A span adds to and subtracts from another, multiplies and divides by a
count, and divides by another span:

```
use thruput_xdr::types::{TimePoint, TimeSpan};

let period = TimeSpan::from_days(30);
let start = TimePoint::UNIX_EPOCH + TimeSpan::from_secs(1_700_000_000);
let now = start + TimeSpan::from_days(75);

// Which period `now` falls in, and how far into it.
let (index, into_period) = (now - start).checked_div_rem(period).unwrap();
assert_eq!((index, into_period), (2, TimeSpan::from_days(15)));
assert_eq!((now - start) / period, 2);
assert_eq!((now - start) % period, TimeSpan::from_days(15));
assert_eq!(period / 2, TimeSpan::from_days(15));
```

### Never

[`TimePoint::MAX`] is the latest timepoint, and the value for "never": a
deadline that no block reaches. [`TimePoint::saturating_add`] stops there.
[`BlockHeight::MAX`] is the same for a height.

### Overflow

Every arithmetic operator on these types checks for overflow in every build
profile and panics when it happens, as `core::time` does and the integer
primitives do not: a deadline that silently wrapped into the past would be
a security bug in a contract. Dividing by zero, or by [`TimeSpan::ZERO`],
panics too. The `checked_*` methods (and, on `TimePoint`, the
`saturating_*` methods) handle the edge without panicking.

Subtracting a later timepoint from an earlier one panics too, rather than
saturating as `std::time::Instant` does. So an age check such as
`now - observed <= max_age` rejects an observation from the future instead
of reading it as fresh. [`TimePoint::duration_since`] is the saturating
form, for the time left before a deadline, and
[`TimePoint::checked_duration_since`] returns `None` when the argument is
later. Subtracting one height from another is a plain signed difference.

### Hosts

Code that runs outside a contract, such as a node, an indexer or a test
environment, holds times and heights as plain numbers at its edges: a
clock, a database column, a JSON field. For it there is one conversion pair
on each type, named for what the number counts:

| Type | From a number | To a number |
|---|---|---|
| `TimePoint` | `TimePoint::from_unix_nanos` | `TimePoint::as_unix_nanos` |
| `TimeSpan` | [`TimeSpan::from_nanos`] | [`TimeSpan::as_nanos`] |
| `BlockHeight` | `BlockHeight::from_blocks` | `BlockHeight::as_blocks` |

The `TimePoint` and `BlockHeight` pairs are compiled out of `riscv32`
builds, so they are not there for a contract to call: a contract reads the
block's timepoint and height from the syscalls, receives others as
arguments or from storage, and derives the rest by arithmetic. A contract's
native tests build for the host and do have them, to set the time and
height a test runs at. Contract code that calls one compiles in those tests
and fails when built for the chain.

### Printing and encoding

`Debug` prints a timepoint as an RFC 3339 UTC timestamp, and a span as
[`core::time::Duration`] prints, rather than as a bare count of the unit.
`Display` prints a height as its number of blocks.

Each of the three encodes as its one integer: a `TimePoint` and a
`TimeSpan` as an unsigned 64-bit count of nanoseconds, a `BlockHeight` as a
signed 64-bit count of blocks.
