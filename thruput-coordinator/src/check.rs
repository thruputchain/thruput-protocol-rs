//! The one check each untrusted type the coordinator receives must pass
//! ([`xdrs::Validate`]), and what a type shows before it ([`xdrs::Claims`]).
//!
//! A check asks the receiver only what it alone knows: the validators it
//! knows and by which keys ([`KnownValidators`]), and which discovery
//! snapshots it wants ([`Discovery`]). Everything else, the signatures
//! included, is checked here.

use crate::{
    BlockHeight, BristleconeEnvelope, BristleconeSignedQuorumSetSnapshot,
    BristleconeSignedValidatorInfoSnapshot, DogwoodDelivery,
    DogwoodDeliveryEnvelope, MissingBlocks, MissingProposal, MissingSlot,
    MissingTxs, Signature, SignedMissingBlocks, SignedMissingProposal,
    SignedMissingSlot, SignedMissingTxs, TimePoint, ValidatorID,
    ValidatorPublicKey,
};
use sha2::{Digest as _, Sha256};

/// The ID of the validator whose key is `key`: the SHA-256 hash of the
/// key's XDR encoding, scheme discriminant included. A key hashes to
/// exactly one ID, and an ID reveals nothing about its key.
pub fn validator_id(key: &ValidatorPublicKey) -> ValidatorID {
    ValidatorID::from(<[u8; 32]>::from(Sha256::digest(encode(key))))
}

/// Whether `signature` is `key`'s Ed25519 signature over the XDR encoding
/// of `value`, by ZIP-215: cofactored, accepting non-canonical and
/// small-order points. No key or signature in another scheme verifies.
pub fn verifies_xdr<T: xdrs::WriteXDR>(
    key: &ValidatorPublicKey,
    value: &T,
    signature: &Signature,
) -> bool {
    verifies(key, &encode(value), signature)
}

/// Whether `signature` is `key`'s signature over `delivery`'s message (see
/// [`dogwood_delivery_message`]).
pub fn verifies_dogwood_delivery(
    key: &ValidatorPublicKey,
    delivery: &DogwoodDelivery,
    signature: &Signature,
) -> bool {
    verifies(key, &dogwood_delivery_message(delivery), signature)
}

/// `cxs(DomainSeparator("DogwoodDelivery"))`, which starts the message a
/// dogwood delivery's signature signs: an `ext` of 0, the length of the name,
/// and the name.
const DOGWOOD_DELIVERY_DOMAIN_SEPARATOR: &[u8] = b"\x00\x0fDogwoodDelivery";

/// 49 bytes: the domain separator and a 32-byte BLAKE3 digest.
pub const DOGWOOD_DELIVERY_MESSAGE_LEN: usize =
    DOGWOOD_DELIVERY_DOMAIN_SEPARATOR.len() + blake3::OUT_LEN;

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
pub fn dogwood_delivery_message(
    delivery: &DogwoodDelivery,
) -> [u8; DOGWOOD_DELIVERY_MESSAGE_LEN] {
    let mut message = [0u8; DOGWOOD_DELIVERY_MESSAGE_LEN];
    let (separator, digest) =
        message.split_at_mut(DOGWOOD_DELIVERY_DOMAIN_SEPARATOR.len());
    separator.copy_from_slice(DOGWOOD_DELIVERY_DOMAIN_SEPARATOR);
    digest.copy_from_slice(blake3::hash(&encode(delivery)).as_bytes());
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

/// An envelope's party and slot, for reporting one that fails its check.
impl xdrs::Claims for BristleconeEnvelope {
    type Claimed<'a> = (ValidatorID, i64);

    fn claims(&self) -> (ValidatorID, i64) {
        (self.note.party, self.note.slot)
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

/// Each signed repair request: every height it names is non-negative, which
/// costs no signature check and so comes first, and its caller is a
/// validator the receiver knows, who signed it.
macro_rules! signed_request {
    ($($signed:ident . $payload:ident),* $(,)?) => {$(
        impl xdrs::Validate for $signed {
            type Context<'a> = dyn KnownValidators + 'a;
            type Error = RequestRefused;

            fn validate(&self, known: &(dyn KnownValidators + '_)) -> Result<(), RequestRefused> {
                if !self.$payload.heights().all(|height| height.as_blocks() >= 0) {
                    return Err(RequestRefused::InvalidHeight);
                }
                let key = signer_key(known, self.signer).map_err(RequestRefused::Caller)?;
                if verifies_xdr(&key, &self.$payload, &self.signature) {
                    Ok(())
                } else {
                    Err(RequestRefused::Caller(SignerRefused::BadSignature {
                        signer: self.signer,
                    }))
                }
            }
        }
    )*};
}

signed_request! {
    SignedMissingTxs.missing_txs,
    SignedMissingProposal.missing_proposal,
    SignedMissingSlot.missing_slot,
    SignedMissingBlocks.missing_blocks,
}

/// Which discovery snapshots a receiver wants.
pub trait Discovery {
    /// Whether it wants a snapshot of `validator` at `timestamp`: one it
    /// keeps snapshots of, newer than the one it keeps.
    fn wants(&self, validator: &ValidatorID, timestamp: TimePoint) -> bool;
}

/// What a discovery snapshot claims: the validator it describes, and when
/// that validator signed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotClaims {
    pub validator: ValidatorID,
    pub timestamp: TimePoint,
}

/// Why a discovery snapshot was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotRefused {
    /// The receiver does not want it (see [`Discovery::wants`]).
    Unwanted,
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

/// A quorum-set snapshot: the receiver wants it, and the validator it
/// describes, its signer, signed it.
impl xdrs::Validate for BristleconeSignedQuorumSetSnapshot {
    type Context<'a> = dyn Discovery + 'a;
    type Error = SnapshotRefused;

    fn validate(
        &self,
        discovery: &(dyn Discovery + '_),
    ) -> Result<(), SnapshotRefused> {
        let SnapshotClaims {
            validator,
            timestamp,
        } = xdrs::Claims::claims(self);
        if !discovery.wants(&validator, timestamp) {
            return Err(SnapshotRefused::Unwanted);
        }
        if verifies_xdr(
            &self.signer.public_key,
            &self.quorum_set_snapshot,
            &self.signature,
        ) {
            Ok(())
        } else {
            Err(SnapshotRefused::BadSignature { signer: validator })
        }
    }
}

impl xdrs::Claims for BristleconeSignedQuorumSetSnapshot {
    type Claimed<'a> = SnapshotClaims;

    fn claims(&self) -> SnapshotClaims {
        SnapshotClaims {
            validator: validator_id(&self.signer.public_key),
            timestamp: self.quorum_set_snapshot.timestamp,
        }
    }
}

/// A validator-info snapshot: the receiver wants it, and the validator it
/// describes signed it.
impl xdrs::Validate for BristleconeSignedValidatorInfoSnapshot {
    type Context<'a> = dyn Discovery + 'a;
    type Error = SnapshotRefused;

    fn validate(
        &self,
        discovery: &(dyn Discovery + '_),
    ) -> Result<(), SnapshotRefused> {
        let SnapshotClaims {
            validator,
            timestamp,
        } = xdrs::Claims::claims(self);
        if !discovery.wants(&validator, timestamp) {
            return Err(SnapshotRefused::Unwanted);
        }
        let signer = &self.signer.public_key;
        if *signer != self.validator_snapshot.validator.public_key {
            return Err(SnapshotRefused::NotSelfSigned {
                signer: validator_id(signer),
                validator,
            });
        }
        if verifies_xdr(signer, &self.validator_snapshot, &self.signature) {
            Ok(())
        } else {
            Err(SnapshotRefused::BadSignature { signer: validator })
        }
    }
}

impl xdrs::Claims for BristleconeSignedValidatorInfoSnapshot {
    type Claimed<'a> = SnapshotClaims;

    fn claims(&self) -> SnapshotClaims {
        SnapshotClaims {
            validator: validator_id(
                &self.validator_snapshot.validator.public_key,
            ),
            timestamp: self.validator_snapshot.timestamp,
        }
    }
}
