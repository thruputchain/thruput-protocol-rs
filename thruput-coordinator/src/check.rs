//! The one check each untrusted type the coordinator receives must pass
//! ([`xdrs::Validate`]), and what a type shows before it ([`xdrs::Claims`]).
//!
//! A check asks the receiver only what it alone knows: the validators it
//! knows and by which keys ([`KnownValidators`]), the request a reply answers,
//! or the validator a payload came from. Everything else, signatures and
//! hashes included, is checked here. A receiver decides on a value's
//! claims whether to check it at all.
//!
//! The checks that hash transactions are [`xdrs::ValidateAsync`] impls: they
//! spread the hashing over tasks of the Tokio runtime they run on. The
//! others are [`xdrs::Validate`] impls.

use crate::{
    BlockHeight, BristleconeEnvelope, BristleconeSignedQuorumSetSnapshot,
    BristleconeSignedValidatorInfoSnapshot, ConsensusBasis, DisseminatedBasis,
    DogwoodDelivery, DogwoodDeliveryEnvelope, DogwoodRouting, DogwoodTree,
    MissingBlocks, MissingProposal, MissingSlot, MissingTxs, MissingValues,
    RepairedBlocks, RepairedProposal, RepairedTxs, RepairedValues, SHA256Hash,
    Signature, SignedMissingBlocks, SignedMissingProposal, SignedMissingSlot,
    SignedMissingTxs, SignedMissingValues, TimePoint, ValidatorID,
    ValidatorPublicKey,
    commitment::{map, proposal_txs_hash_in},
    kRepairMaxValues,
};
use anyhow::{Context as _, bail, ensure};
use sha2::{Digest as _, Sha256};
use std::collections::HashSet;
use std::num::NonZeroU64;
use std::sync::Arc;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignerRefused {
    /// The receiver does not know the signer.
    #[error("the receiver does not know the signer")]
    Unknown { signer: ValidatorID },
    /// The key the receiver knows the signer by hashes to another ID. The
    /// receiver's contract is broken: a signature under any other key proves
    /// nothing about the signer.
    #[error("the key known for the signer hashes to another ID")]
    KeyMismatch {
        signer: ValidatorID,
        found: ValidatorID,
    },
    /// The signature does not verify under the signer's key.
    #[error("the signature does not verify under the signer's key")]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RequestRefused {
    /// It names a negative block height.
    #[error("a negative block height")]
    InvalidHeight,
    /// Its block spans are not each non-empty and ascending with a gap
    /// between each and the next: the one encoding of the heights they cover.
    #[error("block spans that are not canonical")]
    NonCanonicalSpans,
    /// Its block spans cover more heights than the receiver serves for one
    /// request.
    #[error("block spans that cover too many heights")]
    TooManyHeights,
    /// It asks for no values, or for more than a reply holds.
    #[error("{max_values} values asked for, not 1 to {kRepairMaxValues}")]
    ValueCount { max_values: u32 },
    /// Its caller failed its check.
    #[error("the caller failed its check")]
    Caller(#[source] SignerRefused),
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

impl RequestedHeights for MissingValues {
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

/// A signed request for values: as each repair request, and it asks for no
/// more than a reply holds, which is checked before the signature.
impl xdrs::Validate for SignedMissingValues {
    type Context<'a> = dyn KnownValidators + 'a;
    type Error = RequestRefused;

    fn validate(
        &self,
        known: &(dyn KnownValidators + '_),
    ) -> Result<(), RequestRefused> {
        let request = &self.missing_values;
        non_negative(request)?;
        let max_values = request.max_values;
        if !(1..=kRepairMaxValues).contains(&max_values) {
            return Err(RequestRefused::ValueCount { max_values });
        }
        signed_by(known, self.signer, request, &self.signature)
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SnapshotRefused {
    /// Validator info signed by a validator other than the one it
    /// describes. Any node may relay a snapshot, but only the validator it
    /// describes may sign it.
    #[error("signed by a validator other than the one it describes")]
    NotSelfSigned {
        signer: ValidatorID,
        validator: ValidatorID,
    },
    /// Its signature does not verify under the key it names.
    #[error("the signature does not verify under the signer's key")]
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

/// Whether the basis that `find` finds in `owner` holds the transactions that
/// its value commits to, at a valid height. On success no task holds `owner`.
async fn check_basis<O, F>(owner: &Arc<O>, find: F) -> anyhow::Result<()>
where
    O: Send + Sync + 'static,
    F: Fn(&O) -> &ConsensusBasis + Clone + Send + Sync + 'static,
{
    let basis = find(owner);
    let height = basis.value.proposal_header.block_height;
    ensure!(height.as_blocks() >= 0, "negative block height {height}");
    let (txs, data) = (
        basis.proposal_txs.signed_hash.items(),
        basis.proposal_txs.nondeterministic_data.items(),
    );
    ensure!(
        txs == data,
        "{txs} transactions with nondeterministic data for {data}"
    );
    let committed = &basis.value.proposal_txs_hash;
    let hash = proposal_txs_hash_in(owner, move |owner: &O| {
        &find(owner).proposal_txs
    })
    .await?;
    ensure!(
        hash == *committed,
        "the transactions are not the ones the value commits to"
    );
    Ok(())
}

/// The value that a check shared with its tasks, all of which have ended.
fn unshare<T>(value: Arc<T>) -> T {
    Arc::into_inner(value).expect("a check's tasks let go of its value")
}

/// A disseminated basis holds the transactions that its value commits to.
/// Nothing says who proposed the value: consensus decides on it.
impl xdrs::ValidateAsync for DisseminatedBasis {
    type Context<'a> = ();
    type Error = anyhow::Error;

    async fn validate_async(self, (): &()) -> anyhow::Result<Self> {
        let payload = Arc::new(self);
        check_basis(&payload, |payload: &Self| &payload.basis).await?;
        Ok(unshare(payload))
    }
}

/// Claims its height, so that a receiver can drop a basis at a height it has
/// no use for before the check hashes it.
impl xdrs::Claims for DisseminatedBasis {
    type Claimed<'a> = BlockHeight;

    fn claims(&self) -> BlockHeight {
        self.basis.value.proposal_header.block_height
    }
}

/// Transactions per hashing job.
const JOB_TXS: usize = 64;

/// Repaired transactions are the ones asked for, in the request's order.
impl xdrs::ValidateAsync for RepairedTxs {
    type Context<'a> = MissingTxs;
    type Error = anyhow::Error;

    async fn validate_async(
        self,
        request: &MissingTxs,
    ) -> anyhow::Result<Self> {
        let reply = Arc::new(self);
        let asked = &request.signed_tx_hashes;
        ensure!(
            reply.txs.len() == asked.len(),
            "{} transactions where {} were asked for",
            reply.txs.len(),
            asked.len()
        );
        let hashes = {
            let reply = Arc::clone(&reply);
            map(asked.len().div_ceil(JOB_TXS), move |job| {
                let start = job * JOB_TXS;
                reply.txs[start..]
                    .iter()
                    .take(JOB_TXS)
                    .map(|tx| SHA256Hash::from(sha256_xdr(tx)))
                    .collect::<Vec<_>>()
            })
            .await?
        };
        let mismatch = hashes
            .iter()
            .flatten()
            .zip(asked.iter())
            .position(|(found, asked)| found != asked);
        if let Some(index) = mismatch {
            bail!("transaction {index} is not the one asked for");
        }
        Ok(unshare(reply))
    }
}

/// The SHA-256 hash of `value`'s XDR encoding.
fn sha256_xdr<T: xdrs::WriteXDR>(value: &T) -> [u8; 32] {
    Sha256::digest(encode(value)).into()
}

/// A repaired proposal is the basis of the value asked for, at the height
/// asked for. A source that does not have it answers with none, which
/// passes.
impl xdrs::ValidateAsync for RepairedProposal {
    type Context<'a> = MissingProposal;
    type Error = anyhow::Error;

    async fn validate_async(
        self,
        request: &MissingProposal,
    ) -> anyhow::Result<Self> {
        let Some(basis) = self.basis else {
            return Ok(self);
        };
        let found = basis.value.proposal_header.block_height;
        let asked = request.block_height;
        ensure!(
            found == asked,
            "a value at height {found} where height {asked} was asked for"
        );
        ensure!(
            sha256_xdr(&basis.value) == **request.value_hash,
            "the value is not the one asked for"
        );
        let basis = Arc::new(basis);
        check_basis(&basis, |basis| basis).await?;
        Ok(Self {
            basis: Some(unshare(basis)),
        })
    }
}

/// Repaired blocks are at heights asked for, one at each, and each has a
/// valid basis. The heights cost no hashing and so come first. Whether a
/// block's transactions are the ones its basis names shows only once they
/// are decoded, which is left to the receiver.
impl xdrs::ValidateAsync for RepairedBlocks {
    type Context<'a> = MissingBlocks;
    type Error = anyhow::Error;

    async fn validate_async(
        self,
        request: &MissingBlocks,
    ) -> anyhow::Result<Self> {
        let reply = Arc::new(self);
        let mut heights = Vec::with_capacity(reply.blocks.len());
        let mut seen = HashSet::new();
        for block in reply.blocks.iter() {
            let height =
                block.consensus_basis.value.proposal_header.block_height;
            let requested = request.spans.iter().any(|span| {
                span.from_block_height <= height
                    && height < span.to_block_height
            });
            ensure!(requested, "no span asked for height {height}");
            ensure!(seen.insert(height), "two blocks at height {height}");
            heights.push(height);
        }
        for (index, height) in heights.into_iter().enumerate() {
            check_basis(&reply, move |reply: &RepairedBlocks| {
                &reply.blocks[index].consensus_basis
            })
            .await
            .with_context(|| format!("the block at height {height}"))?;
        }
        Ok(unshare(reply))
    }
}

/// Repaired values are the one asked for, then each one's parent, by hash and
/// height, and no more than were asked for. A source that lacks some answers
/// with fewer, or none, which passes.
impl xdrs::Validate for RepairedValues {
    type Context<'a> = MissingValues;
    type Error = anyhow::Error;

    fn validate(&self, request: &MissingValues) -> anyhow::Result<()> {
        let (found, asked) = (self.values.len(), request.max_values);
        ensure!(
            u32::try_from(found).is_ok_and(|found| found <= asked),
            "{found} values where at most {asked} were asked for"
        );
        let mut hash = &request.value_hash;
        for (depth, value) in (0i64..).zip(self.values.iter()) {
            ensure!(
                sha256_xdr(value) == ***hash,
                "value {depth} is not the one its successor names"
            );
            let height = value.proposal_header.block_height;
            ensure!(
                request.block_height.checked_blocks_since(height)
                    == Some(depth),
                "value {depth} is at height {height}, asked for from {}",
                request.block_height
            );
            hash = &value.prev_hash;
        }
        Ok(())
    }
}

/// A routing message holds route trees rooted at the validator it came from.
impl xdrs::Validate for DogwoodRouting {
    type Context<'a> = ValidatorID;
    type Error = anyhow::Error;

    fn validate(&self, source: &ValidatorID) -> anyhow::Result<()> {
        let invalid =
            self.routes.iter().position(|r| !is_route_from(source, r));
        if let Some(index) = invalid {
            bail!(
                "route {index} is not a tree of distinct validators rooted \
                 at the message's source"
            );
        }
        Ok(())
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
