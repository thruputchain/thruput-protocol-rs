//! The one check each untrusted type the coordinator receives must pass
//! ([`xdrs::Validate`]), and what a type shows before it ([`xdrs::Claims`]).
//!
//! A check asks the receiver only what it alone knows: the validators it
//! knows and by which keys ([`KnownValidators`]), the request a reply answers,
//! or the validator a payload came from. Everything else, signatures and
//! hashes included, is checked here. A receiver decides on a value's
//! claims whether to check it at all.

use crate::{
    BatchValidationError, BlockHeight, BristleconeEnvelope,
    BristleconeSignedQuorumSetSnapshot,
    BristleconeSignedValidatorInfoSnapshot, ConsensusBasis, DisseminatedBasis,
    DogwoodDelivery, DogwoodDeliveryEnvelope, DogwoodRouting, DogwoodTree,
    MissingBlocks, MissingProposal, MissingSlot, MissingTxs, RepairedBlocks,
    RepairedProposal, RepairedSlot, RepairedTxs, Signature,
    SignedMissingBlocks, SignedMissingProposal, SignedMissingSlot,
    SignedMissingTxs, SubmittedTransactions, TimePoint, ValidatorID,
    ValidatorPublicKey, commitment::proposal_txs_hash,
};
use sha2::{Digest as _, Sha256};
use std::collections::HashSet;
use std::num::NonZeroUsize;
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

/// The most threads that hash one batch of a basis under check.
const HASH_THREADS: NonZeroUsize = NonZeroUsize::new(20).unwrap();

/// Why a consensus basis was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BasisRefused {
    /// Its block height is negative.
    InvalidHeight,
    /// The segments of one of its batches do not add up.
    Batch(BatchValidationError),
    /// It lists another number of transactions than of their
    /// nondeterministic data.
    CountMismatch { txs: u64, data: u64 },
    /// Its transactions are not the ones its value commits to.
    HashMismatch,
}

/// Whether `basis` holds the transactions that its value commits to, at a
/// valid height.
fn check_basis(basis: &ConsensusBasis) -> Result<(), BasisRefused> {
    if basis.value.proposal_header.block_height.as_blocks() < 0 {
        return Err(BasisRefused::InvalidHeight);
    }
    let proposal_txs = &basis.proposal_txs;
    let (txs, data) = (
        proposal_txs.signed_hash.items(),
        proposal_txs.nondeterministic_data.items(),
    );
    if txs != data {
        return Err(BasisRefused::CountMismatch { txs, data });
    }
    let hash = proposal_txs_hash(proposal_txs, HASH_THREADS)
        .map_err(BasisRefused::Batch)?;
    if hash != basis.value.proposal_txs_hash {
        return Err(BasisRefused::HashMismatch);
    }
    Ok(())
}

/// A disseminated basis holds the transactions that its value commits to.
/// Nothing says who proposed the value: consensus decides on it.
impl xdrs::Validate for DisseminatedBasis {
    type Context<'a> = ();
    type Error = BasisRefused;

    fn validate(&self, (): &()) -> Result<(), BasisRefused> {
        check_basis(&self.basis)
    }
}

/// Disseminated transactions: the segments of their batch add up. The
/// transactions themselves are not checked, nor who submitted them.
impl xdrs::Validate for SubmittedTransactions {
    type Context<'a> = ();
    type Error = BatchValidationError;

    fn validate(&self, (): &()) -> Result<(), BatchValidationError> {
        self.transactions.validate()
    }
}

/// Why repaired transactions were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxsRefused {
    /// It holds another number of transactions than were asked for.
    CountMismatch { asked: usize, found: usize },
    /// The transaction at `index` is not the one asked for there.
    HashMismatch { index: usize },
}

/// Repaired transactions are the ones asked for, in the request's order.
impl xdrs::Validate for RepairedTxs {
    type Context<'a> = MissingTxs;
    type Error = TxsRefused;

    fn validate(&self, request: &MissingTxs) -> Result<(), TxsRefused> {
        let asked = &request.signed_tx_hashes;
        if self.txs.len() != asked.len() {
            return Err(TxsRefused::CountMismatch {
                asked: asked.len(),
                found: self.txs.len(),
            });
        }
        let mismatch = self
            .txs
            .iter()
            .zip(asked.iter())
            .position(|(tx, hash)| sha256_xdr(tx) != **hash);
        match mismatch {
            Some(index) => Err(TxsRefused::HashMismatch { index }),
            None => Ok(()),
        }
    }
}

/// The SHA-256 hash of `value`'s XDR encoding.
fn sha256_xdr<T: xdrs::WriteXDR>(value: &T) -> [u8; 32] {
    Sha256::digest(encode(value)).into()
}

/// Why a repaired proposal was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalRefused {
    /// Its value is at another height than was asked for.
    HeightMismatch {
        asked: BlockHeight,
        found: BlockHeight,
    },
    /// Its value is not the one asked for.
    ValueMismatch,
    /// Its basis failed its check.
    Basis(BasisRefused),
}

/// A repaired proposal is the basis of the value asked for, at the height
/// asked for. A source that does not have it answers with none, which
/// passes.
impl xdrs::Validate for RepairedProposal {
    type Context<'a> = MissingProposal;
    type Error = ProposalRefused;

    fn validate(
        &self,
        request: &MissingProposal,
    ) -> Result<(), ProposalRefused> {
        let Some(basis) = &self.basis else {
            return Ok(());
        };
        let found = basis.value.proposal_header.block_height;
        if found != request.block_height {
            return Err(ProposalRefused::HeightMismatch {
                asked: request.block_height,
                found,
            });
        }
        if sha256_xdr(&basis.value) != **request.value_hash {
            return Err(ProposalRefused::ValueMismatch);
        }
        check_basis(basis).map_err(ProposalRefused::Basis)
    }
}

/// Why a repaired slot was refused: an envelope in it claims slot `found`,
/// not the one asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotMismatch {
    pub asked: u64,
    pub found: i64,
}

/// A repaired slot holds only envelopes that claim the slot asked for. Each
/// still has its own check to pass.
impl xdrs::Validate for RepairedSlot {
    type Context<'a> = MissingSlot;
    type Error = SlotMismatch;

    fn validate(&self, request: &MissingSlot) -> Result<(), SlotMismatch> {
        let asked = request.slot;
        for envelope in self.envelopes.iter() {
            let (_, found) = envelope.claims();
            if u64::try_from(found) != Ok(asked) {
                return Err(SlotMismatch { asked, found });
            }
        }
        Ok(())
    }
}

/// Why repaired blocks were refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlocksRefused {
    /// No span asked for this block's height.
    NotRequested { height: BlockHeight },
    /// Two blocks are at this height.
    Repeated { height: BlockHeight },
    /// The basis of the block at this height failed its check.
    Basis {
        height: BlockHeight,
        refused: BasisRefused,
    },
}

/// Repaired blocks are at heights asked for, one at each, and each has a
/// valid basis. The heights cost no hashing and so come first. Whether a
/// block's transactions are the ones its basis names shows only once they
/// are decoded, which is left to the receiver.
impl xdrs::Validate for RepairedBlocks {
    type Context<'a> = MissingBlocks;
    type Error = BlocksRefused;

    fn validate(&self, request: &MissingBlocks) -> Result<(), BlocksRefused> {
        let mut heights = HashSet::new();
        for block in self.blocks.iter() {
            let height =
                block.consensus_basis.value.proposal_header.block_height;
            let requested = request.spans.iter().any(|span| {
                span.from_block_height <= height
                    && height < span.to_block_height
            });
            if !requested {
                return Err(BlocksRefused::NotRequested { height });
            }
            if !heights.insert(height) {
                return Err(BlocksRefused::Repeated { height });
            }
        }
        for block in self.blocks.iter() {
            let basis = &block.consensus_basis;
            check_basis(basis).map_err(|refused| BlocksRefused::Basis {
                height: basis.value.proposal_header.block_height,
                refused,
            })?;
        }
        Ok(())
    }
}

/// Why a routing message was refused: the route at `index` is not a tree of
/// distinct validators rooted at the message's source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidRoute {
    pub index: usize,
}

/// A routing message holds route trees rooted at the validator it came from.
impl xdrs::Validate for DogwoodRouting {
    type Context<'a> = ValidatorID;
    type Error = InvalidRoute;

    fn validate(&self, source: &ValidatorID) -> Result<(), InvalidRoute> {
        match self.routes.iter().position(|r| !is_route_from(source, r)) {
            Some(index) => Err(InvalidRoute { index }),
            None => Ok(()),
        }
    }
}

/// Whether `nodes` lists, in pre-order, exactly one tree of distinct
/// validators, rooted at `source`.
fn is_route_from(source: &ValidatorID, nodes: &DogwoodTree) -> bool {
    if nodes.first().is_none_or(|root| root.node != *source) {
        return false;
    }
    let mut seen = HashSet::with_capacity(nodes.len());
    // How many subtrees the nodes read so far still call for.
    let mut due: u64 = 1;
    for node in nodes.iter() {
        if due == 0 || !seen.insert(node.node) {
            return false;
        }
        due = due - 1 + u64::from(node.num_children);
    }
    due == 0
}
