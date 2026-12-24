//! The hashes that commit to a block's transactions: that of a
//! [`ParallelBatch`], and the [`ProposalTxsHash`] of a [`ProposalTxs`]. Both
//! hash on the calling thread, which takes tens of milliseconds for a full
//! block: an async caller moves them off its runtime's workers.

use crate::{
    BatchCommit, BatchValidationError, ExtensionPoint, ParallelBatch,
    ProposalTxs, ProposalTxsCommit, ProposalTxsHash, SHA256Hash,
};
use sha2::{Digest as _, Sha256};
use thruput_xdr::domain_separator::{PARALLEL_BATCH, PROPOSAL_TXS};
use xdrs::VecM;

/// The hash that commits to `batch`:
///
/// ```text
/// sha256(cxs(DomainSeparator("ParallelBatch")) || cxs(BatchCommit))
/// ```
///
/// of the [`BatchCommit`] made from it. Fails if the batch's segments do not
/// add up to its bytes.
pub fn parallel_batch_hash(
    batch: &ParallelBatch,
) -> Result<SHA256Hash, BatchValidationError> {
    batch.validate()?;

    let mut rest: &[u8] = batch.xdr.as_ref();
    let mut segment_hashes = Vec::with_capacity(batch.segment_bytes.len());
    for &segment_bytes in batch.segment_bytes.iter() {
        let (segment, after) = rest.split_at(segment_bytes as usize);
        let hash: [u8; 32] = Sha256::digest(segment).into();
        segment_hashes.push(SHA256Hash::from(hash));
        rest = after;
    }

    let commit = BatchCommit {
        ext: ExtensionPoint::_0,
        segment_tokens: batch.segment_tokens.clone(),
        segment_bytes: batch.segment_bytes.clone(),
        segment_hashes: VecM(segment_hashes),
    };
    Ok(SHA256Hash::from(separated_hash(PARALLEL_BATCH, &commit)))
}

/// The hash that a consensus value commits to `proposal_txs` with:
///
/// ```text
/// sha256(cxs(DomainSeparator("ProposalTxs")) || cxs(ProposalTxsCommit))
/// ```
///
/// of the [`ProposalTxsCommit`] made from it.
pub fn proposal_txs_hash(
    proposal_txs: &ProposalTxs,
) -> Result<ProposalTxsHash, BatchValidationError> {
    let commit = ProposalTxsCommit {
        ext: proposal_txs.ext.clone(),
        signed_hash_hash: parallel_batch_hash(&proposal_txs.signed_hash)?,
        nondeterministic_data_hash: parallel_batch_hash(
            &proposal_txs.nondeterministic_data,
        )?,
    };
    Ok(ProposalTxsHash::new(SHA256Hash::from(separated_hash(
        PROPOSAL_TXS,
        &commit,
    ))))
}

/// The SHA-256 hash of `separator`, then the CXS encoding of `commit`.
fn separated_hash<T: xdrs::WriteXDR>(
    separator: &[u8],
    commit: &T,
) -> [u8; 32] {
    let commit = xdrs::cxs::encode(commit)
        .expect("a commitment to a value within its bounds encodes");
    Sha256::new()
        .chain_update(separator)
        .chain_update(commit)
        .finalize()
        .into()
}
