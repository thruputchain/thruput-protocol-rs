//! Domain separators as compile-time constants.
//!
//! A domain-separated message or hash starts with
//! `cxs(DomainSeparator { ext: 0, domain_separator: <name> })` (see
//! [`DomainSeparator`]). The constants here hold those prefix bytes, computed
//! at compile time; [`domain_separator!`](crate::domain_separator!) makes more.
//!
//! [`DomainSeparator`] itself can't be built in a `const` when `alloc` is on,
//! since its `BytesM<256>` then holds a `Vec`. So the prefix is encoded from
//! [`DomainSeparatorRef`], a copy of it with a borrowed name that encodes to
//! the same bytes. A compile-time check below fails if `DomainSeparator`'s
//! fields change, and a test checks every constant against `cxs::encode` of
//! the real type.

use crate::preimage::DomainSeparator;
use crate::types::ExtensionPoint;
use xdrs::{BytesM, ConstWriteXDR, WriteXDR};

/// Domain separator for pubkey account addresses:
/// `sha256( PUBKEY_ACCOUNT || cxs(PubkeyAccountPreimage) )`.
pub const PUBKEY_ACCOUNT: &[u8] = crate::domain_separator!(b"PubkeyAccount");

/// Domain separator for public key hashes:
/// `sha256( PUBLIC_KEY || cxs(PublicKey) )`.
pub const PUBLIC_KEY: &[u8] = crate::domain_separator!(b"PublicKey");

/// Domain separator for transaction signature preimages.
pub const TRANSACTION: &[u8] = crate::domain_separator!(b"Transaction");

/// Domain separator for the transaction proposal hash in a consensus value.
pub const PROPOSAL_TXS: &[u8] = crate::domain_separator!(b"ProposalTxs");

/// Domain separator for each parallel batch hash in a transaction proposal.
pub const PARALLEL_BATCH: &[u8] = crate::domain_separator!(b"ParallelBatch");

/// Domain separator for the message a dogwood delivery's signature signs.
pub const DOGWOOD_DELIVERY: &[u8] =
    crate::domain_separator!(b"DogwoodDelivery");

/// The CXS-encoded domain-separator prefix for `name`, as a `&'static [u8]`
/// computed at compile time:
///
/// ```
/// const SEP: &[u8] = thruput_xdr::domain_separator!(b"Example");
/// assert_eq!(SEP, b"\x00\x07Example");
/// ```
///
/// `name` must be a constant expression of type `&'static [u8]`, at most 256
/// bytes long (a compile error otherwise).
#[macro_export]
macro_rules! domain_separator {
    ($name:expr) => {{
        const REPR: $crate::domain_separator::DomainSeparatorRef<'static> =
            $crate::domain_separator::DomainSeparatorRef::new($name);
        const BYTES: [u8; REPR.const_cxs_size()] =
            $crate::domain_separator::encode_cxs(&REPR);
        &BYTES as &'static [u8]
    }};
}

/// [`DomainSeparator`] with a borrowed name in place of `BytesM<256>`, so a
/// value can be built in a `const`. It encodes byte for byte like
/// `DomainSeparator`. Used by [`domain_separator!`](crate::domain_separator!).
#[doc(hidden)]
#[derive(ConstWriteXDR, WriteXDR)]
pub struct DomainSeparatorRef<'a> {
    pub ext: ExtensionPoint,
    pub domain_separator: &'a [u8],
}

impl<'a> DomainSeparatorRef<'a> {
    /// A separator named `name`, which must fit `DomainSeparator`'s
    /// `BytesM<256>` (a compile error in a `const` if it doesn't).
    pub const fn new(name: &'a [u8]) -> Self {
        assert!(
            name.len() <= BytesM::<256>::MAX_LEN,
            "domain separator name exceeds BytesM<256>"
        );
        Self {
            ext: ExtensionPoint::_0,
            domain_separator: name,
        }
    }
}

/// CXS-encodes `repr` into `[u8; N]`, where `N` is `repr.const_cxs_size()`.
#[doc(hidden)]
pub const fn encode_cxs<const N: usize>(
    repr: &DomainSeparatorRef<'_>,
) -> [u8; N] {
    let mut w = xdrs::cxs::ConstWriter::<N>::new();
    repr.const_write_cxs(&mut w);
    w.into_bytes()
}

/// Fails to compile if [`DomainSeparator`]'s fields change from
/// `{ ext: ExtensionPoint, domain_separator: BytesM<256> }`, which
/// [`DomainSeparatorRef`] copies. Never called; it is only type-checked.
#[allow(dead_code)]
fn domain_separator_ref_matches(separator: DomainSeparator) {
    let DomainSeparator {
        ext,
        domain_separator,
    } = separator;
    let _: ExtensionPoint = ext;
    let _: BytesM<256> = domain_separator;
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use std::vec::Vec;

    const ALL: [(&[u8], &[u8]); 6] = [
        (PUBKEY_ACCOUNT, b"PubkeyAccount"),
        (PUBLIC_KEY, b"PublicKey"),
        (TRANSACTION, b"Transaction"),
        (PROPOSAL_TXS, b"ProposalTxs"),
        (PARALLEL_BATCH, b"ParallelBatch"),
        (DOGWOOD_DELIVERY, b"DogwoodDelivery"),
    ];

    #[test]
    fn constants_match_cxs_of_domain_separator() {
        for (prefix, name) in ALL {
            let separator = DomainSeparator {
                ext: ExtensionPoint::_0,
                domain_separator: BytesM::try_from(name).unwrap(),
            };
            let encoded: Vec<u8> = xdrs::cxs::encode(&separator).unwrap();
            assert_eq!(prefix, encoded.as_slice(), "{name:?}");
        }
    }

    #[test]
    fn constants_expected_bytes() {
        // 0x00 (ext discriminant), then the CXS length, then the name.
        assert_eq!(PUBKEY_ACCOUNT, b"\x00\x0dPubkeyAccount");
        assert_eq!(DOGWOOD_DELIVERY, b"\x00\x0fDogwoodDelivery");
    }

    #[test]
    fn constants_are_distinct() {
        for (i, (a, _)) in ALL.iter().enumerate() {
            for (b, _) in &ALL[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn longest_name_encodes() {
        const NAME: [u8; 256] = [b'x'; 256];
        const PREFIX: &[u8] = crate::domain_separator!(&NAME);
        let separator = DomainSeparator {
            ext: ExtensionPoint::_0,
            domain_separator: BytesM::try_from(&NAME[..]).unwrap(),
        };
        assert_eq!(PREFIX, xdrs::cxs::encode(&separator).unwrap().as_slice());
    }
}
