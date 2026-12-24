//! The one check each untrusted type the coordinator receives must pass
//! ([`xdrs::Validate`]), and what a type shows before it ([`xdrs::Claims`]).
//!
//! A check asks the receiver only what it alone knows: the validators it
//! knows and by which keys ([`KnownValidators`]). Everything else, the
//! signatures included, is checked here. A receiver decides on a value's
//! claims whether to check it at all.

use crate::{
    BlockHeight, BristleconeEnvelope, BristleconeNote,
    BristleconeSignedQuorumSetSnapshot,
    BristleconeSignedValidatorInfoSnapshot, DogwoodDelivery,
    DogwoodDeliveryEnvelope, MissingBlocks, MissingProposal, MissingSlot,
    MissingTxs, Signature, SignedMissingBlocks, SignedMissingProposal,
    SignedMissingSlot, SignedMissingTxs, TimePoint, ValidatorID,
    ValidatorPublicKey,
};
use sha2::{Digest as _, Sha256};
use std::num::NonZeroU64;
use thruput_xdr::domain_separator::DOGWOOD_DELIVERY;

/// The ID of the validator whose key is `key`: the SHA-256 hash of the
/// key's XDR encoding, scheme discriminant included. A key hashes to
/// exactly one ID, and an ID reveals nothing about its key.
pub fn validator_id(key: &ValidatorPublicKey) -> ValidatorID {
    ValidatorID::from(<[u8; 32]>::from(Sha256::digest(encode(key))))
}

/// Whether `signature` is `key`'s Ed25519 signature over the XDR encoding
/// of `value`, by ZIP-215: cofactored, accepting non-canonical and
/// small-order points. No key or signature in another scheme verifies.
fn verifies_xdr<T: xdrs::WriteXDR>(
    key: &ValidatorPublicKey,
    value: &T,
    signature: &Signature,
) -> bool {
    verifies(key, &encode(value), signature)
}

/// Whether `signature` is `key`'s signature over `delivery`'s message (see
/// [`dogwood_delivery_message`]).
fn verifies_dogwood_delivery(
    key: &ValidatorPublicKey,
    delivery: &DogwoodDelivery,
    signature: &Signature,
) -> bool {
    verifies(key, &dogwood_delivery_message(delivery), signature)
}

/// The message that a dogwood delivery's signature signs:
///
/// ```text
/// cxs(DomainSeparator("DogwoodDelivery")) || BLAKE3-256(xdr(delivery))
/// ```
///
/// A delivery carries a chunk of up to tens of kilobytes; signing the
/// 49-byte message passes over it once, with BLAKE3, in place of Ed25519's
/// two passes with SHA-512. The separator keeps a delivery signature from
/// being taken for one over another object, and since 49 is not a multiple
/// of 4, the message is never the XDR encoding of anything.
pub fn dogwood_delivery_message(delivery: &DogwoodDelivery) -> Vec<u8> {
    let mut message = DOGWOOD_DELIVERY.to_vec();
    message.extend_from_slice(blake3::hash(&encode(delivery)).as_bytes());
    message
}

/// The XDR encoding of `value`. A value that was decoded, or built within
/// its bounds, always encodes.
fn encode<T: xdrs::WriteXDR>(value: &T) -> Vec<u8> {
    xdrs::txs::encode(value).expect("a value within its bounds encodes")
}

fn verifies(
    key: &ValidatorPublicKey,
    message: &[u8],
    signature: &Signature,
) -> bool {
    let (
        ValidatorPublicKey::Ed25519 { ed25519: key },
        Signature::Ed25519 { ed25519: signature },
    ) = (key, signature)
    else {
        return false;
    };
    let Ok(key) = ed25519_zebra::VerificationKey::try_from(**key) else {
        return false;
    };
    let signature = ed25519_zebra::Signature::from_bytes(signature);
    key.verify(&signature, message).is_ok()
}

/// The validators a receiver knows, by the keys it knows them by: a node's
/// horizon.
pub trait KnownValidators {
    /// The key the receiver knows `validator` by, if it knows it.
    fn key(&self, validator: &ValidatorID) -> Option<ValidatorPublicKey>;
}

/// Why a value signed by a validator the receiver must know was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignerRefused {
    /// The receiver does not know the signer.
    Unknown { signer: ValidatorID },
    /// The key the receiver knows the signer by hashes to another ID. The
    /// receiver's contract is broken: a signature under any other key proves
    /// nothing about the signer.
    KeyMismatch {
        signer: ValidatorID,
        found: ValidatorID,
    },
    /// The signature does not verify under the signer's key.
    BadSignature { signer: ValidatorID },
}

/// The key `known` knows `signer` by, if it hashes back to `signer`.
fn signer_key(
    known: &dyn KnownValidators,
    signer: ValidatorID,
) -> Result<ValidatorPublicKey, SignerRefused> {
    let key = known
        .key(&signer)
        .ok_or(SignerRefused::Unknown { signer })?;
    let found = validator_id(&key);
    if found != signer {
        return Err(SignerRefused::KeyMismatch { signer, found });
    }
    Ok(key)
}

/// A consensus envelope: its party is a validator the receiver knows, and
/// signed its note.
impl xdrs::Validate for BristleconeEnvelope {
    type Context<'a> = dyn KnownValidators + 'a;
    type Error = SignerRefused;

    fn validate(
        &self,
        known: &(dyn KnownValidators + '_),
    ) -> Result<(), SignerRefused> {
        let signer = self.note.party;
        let key = signer_key(known, signer)?;
        if verifies_xdr(&key, &self.note, &self.signature) {
            Ok(())
        } else {
            Err(SignerRefused::BadSignature { signer })
        }
    }
}

/// What a consensus envelope claims: its party and slot, for reporting one
/// that fails its check, and the hash of its note (see [`note_hash`]), for a
/// receiver to pass over an envelope whose note it has checked before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeClaims {
    pub party: ValidatorID,
    pub slot: i64,
    pub note_hash: [u8; 32],
}

/// The SHA-256 hash of the XDR encoding of `note`, which identifies what its
/// party states: envelopes that differ only in their signatures share it.
pub fn note_hash(note: &BristleconeNote) -> [u8; 32] {
    Sha256::digest(encode(note)).into()
}

impl xdrs::Claims for BristleconeEnvelope {
    type Claimed<'a> = EnvelopeClaims;

    fn claims(&self) -> EnvelopeClaims {
        EnvelopeClaims {
            party: self.note.party,
            slot: self.note.slot,
            note_hash: note_hash(&self.note),
        }
    }
}

/// A dogwood delivery: its source is a validator the receiver knows, and
/// signed it.
impl xdrs::Validate for DogwoodDeliveryEnvelope {
    type Context<'a> = dyn KnownValidators + 'a;
    type Error = SignerRefused;

    fn validate(
        &self,
        known: &(dyn KnownValidators + '_),
    ) -> Result<(), SignerRefused> {
        let signer = self.delivery.source_id;
        let key = signer_key(known, signer)?;
        if verifies_dogwood_delivery(&key, &self.delivery, &self.signature) {
            Ok(())
        } else {
            Err(SignerRefused::BadSignature { signer })
        }
    }
}

/// Why a repair request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestRefused {
    /// It names a negative block height.
    InvalidHeight,
    /// Its block spans are not each non-empty and ascending with a gap
    /// between each and the next: the one encoding of the heights they cover.
    NonCanonicalSpans,
    /// Its block spans cover more heights than the receiver serves for one
    /// request.
    TooManyHeights,
    /// Its caller failed its check.
    Caller(SignerRefused),
}

/// The block heights a repair request names, which a receiver derives keys
/// from.
trait RequestedHeights {
    fn heights(&self) -> impl Iterator<Item = BlockHeight>;
}

impl RequestedHeights for MissingTxs {
    fn heights(&self) -> impl Iterator<Item = BlockHeight> {
        std::iter::once(self.consensus_value.proposal_header.block_height)
    }
}

impl RequestedHeights for MissingProposal {
    fn heights(&self) -> impl Iterator<Item = BlockHeight> {
        std::iter::once(self.block_height)
    }
}

/// A slot request names no block height.
impl RequestedHeights for MissingSlot {
    fn heights(&self) -> impl Iterator<Item = BlockHeight> {
        std::iter::empty()
    }
}

impl RequestedHeights for MissingBlocks {
    fn heights(&self) -> impl Iterator<Item = BlockHeight> {
        self.spans
            .0
            .iter()
            .flat_map(|span| [span.from_block_height, span.to_block_height])
    }
}

impl MissingBlocks {
    fn canonical(&self) -> bool {
        let mut end = None;
        self.spans.0.iter().all(|span| {
            let canonical = span.from_block_height < span.to_block_height
                && end.is_none_or(|end| end < span.from_block_height);
            end = Some(span.to_block_height);
            canonical
        })
    }

    /// How many heights its spans cover, if that fits a `u64`. The spans must
    /// be canonical.
    fn covered(&self) -> Option<u64> {
        self.spans.0.iter().try_fold(0u64, |covered, span| {
            let width = span
                .to_block_height
                .checked_blocks_since(span.from_block_height)?;
            covered.checked_add(u64::try_from(width).ok()?)
        })
    }
}

/// What a receiver checks a block request against: the validators it knows,
/// and the most heights it serves for one request.
pub struct BlockRequestLimits<'a> {
    pub known: &'a (dyn KnownValidators + 'a),
    pub max_heights: NonZeroU64,
}

/// Whether `signer`, a validator `known` knows, signed `payload`.
fn signed_by<T: xdrs::WriteXDR>(
    known: &dyn KnownValidators,
    signer: ValidatorID,
    payload: &T,
    signature: &Signature,
) -> Result<(), RequestRefused> {
    let key = signer_key(known, signer).map_err(RequestRefused::Caller)?;
    if verifies_xdr(&key, payload, signature) {
        Ok(())
    } else {
        Err(RequestRefused::Caller(SignerRefused::BadSignature {
            signer,
        }))
    }
}

fn non_negative(
    request: &impl RequestedHeights,
) -> Result<(), RequestRefused> {
    if request.heights().all(|height| height.as_blocks() >= 0) {
        Ok(())
    } else {
        Err(RequestRefused::InvalidHeight)
    }
}

/// Each signed repair request: every height it names is non-negative, which
/// costs no signature check and so comes first, and its caller is a
/// validator the receiver knows, who signed it.
macro_rules! signed_request {
    ($($signed:ident . $payload:ident),* $(,)?) => {$(
        impl xdrs::Validate for $signed {
            type Context<'a> = dyn KnownValidators + 'a;
            type Error = RequestRefused;

            fn validate(&self, known: &(dyn KnownValidators + '_)) -> Result<(), RequestRefused> {
                non_negative(&self.$payload)?;
                signed_by(known, self.signer, &self.$payload, &self.signature)
            }
        }
    )*};
}

signed_request! {
    SignedMissingTxs.missing_txs,
    SignedMissingProposal.missing_proposal,
    SignedMissingSlot.missing_slot,
}

/// A signed block request: as each repair request, and its spans also name
/// each height once and cover at most the receiver's limit, all before the
/// signature is checked.
impl xdrs::Validate for SignedMissingBlocks {
    type Context<'a> = BlockRequestLimits<'a>;
    type Error = RequestRefused;

    fn validate(
        &self,
        limits: &BlockRequestLimits<'_>,
    ) -> Result<(), RequestRefused> {
        let request = &self.missing_blocks;
        non_negative(request)?;
        if !request.canonical() {
            return Err(RequestRefused::NonCanonicalSpans);
        }
        if request
            .covered()
            .is_none_or(|covered| covered > limits.max_heights.get())
        {
            return Err(RequestRefused::TooManyHeights);
        }
        signed_by(limits.known, self.signer, request, &self.signature)
    }
}

/// What a discovery snapshot claims: the validator that signed it, which a
/// valid snapshot also describes, and when it signed it. A receiver decides
/// on these which snapshots to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotClaims {
    pub signer: ValidatorID,
    pub timestamp: TimePoint,
}

/// Why a discovery snapshot was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotRefused {
    /// Validator info signed by a validator other than the one it
    /// describes. Any node may relay a snapshot, but only the validator it
    /// describes may sign it.
    NotSelfSigned {
        signer: ValidatorID,
        validator: ValidatorID,
    },
    /// Its signature does not verify under the key it names.
    BadSignature { signer: ValidatorID },
}

/// A quorum-set snapshot: its signer, the validator it describes, signed
/// it.
impl xdrs::Validate for BristleconeSignedQuorumSetSnapshot {
    type Context<'a> = ();
    type Error = SnapshotRefused;

    fn validate(&self, (): &()) -> Result<(), SnapshotRefused> {
        if verifies_xdr(
            &self.signer.public_key,
            &self.quorum_set_snapshot,
            &self.signature,
        ) {
            Ok(())
        } else {
            Err(SnapshotRefused::BadSignature {
                signer: validator_id(&self.signer.public_key),
            })
        }
    }
}

impl xdrs::Claims for BristleconeSignedQuorumSetSnapshot {
    type Claimed<'a> = SnapshotClaims;

    fn claims(&self) -> SnapshotClaims {
        SnapshotClaims {
            signer: validator_id(&self.signer.public_key),
            timestamp: self.quorum_set_snapshot.timestamp,
        }
    }
}

/// A validator-info snapshot: the validator it describes signed it.
impl xdrs::Validate for BristleconeSignedValidatorInfoSnapshot {
    type Context<'a> = ();
    type Error = SnapshotRefused;

    fn validate(&self, (): &()) -> Result<(), SnapshotRefused> {
        let signer = &self.signer.public_key;
        if *signer != self.validator_snapshot.validator.public_key {
            return Err(SnapshotRefused::NotSelfSigned {
                signer: validator_id(signer),
                validator: validator_id(
                    &self.validator_snapshot.validator.public_key,
                ),
            });
        }
        if verifies_xdr(signer, &self.validator_snapshot, &self.signature) {
            Ok(())
        } else {
            Err(SnapshotRefused::BadSignature {
                signer: validator_id(signer),
            })
        }
    }
}

/// Claims the signer, not the validator the info describes, so that info
/// signed by another validator cannot stand in for a validator's own.
impl xdrs::Claims for BristleconeSignedValidatorInfoSnapshot {
    type Claimed<'a> = SnapshotClaims;

    fn claims(&self) -> SnapshotClaims {
        SnapshotClaims {
            signer: validator_id(&self.signer.public_key),
            timestamp: self.validator_snapshot.timestamp,
        }
    }
}
