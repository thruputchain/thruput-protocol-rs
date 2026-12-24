//! The hashes that commit to a block's transactions: that of a
//! [`ParallelBatch`], and the [`ProposalTxsHash`] of a [`ProposalTxs`]. Both
//! hash a batch's segments in parallel.

use crate::{
    BatchCommit, BatchValidationError, ExtensionPoint, ParallelBatch,
    ProposalTxs, ProposalTxsCommit, ProposalTxsHash, SHA256Hash,
};
use sha2::{Digest as _, Sha256};
use std::num::NonZeroUsize;
use std::thread;
use thruput_xdr::domain_separator::{PARALLEL_BATCH, PROPOSAL_TXS};
use xdrs::VecM;

/// The hash that commits to `batch`:
///
/// ```text
/// sha256(cxs(DomainSeparator("ParallelBatch")) || cxs(BatchCommit))
/// ```
///
/// of the [`BatchCommit`] made from it, hashed by at most `max_threads`
/// threads. Fails if the batch's segments do not add up to its bytes.
pub fn parallel_batch_hash(
    batch: &ParallelBatch,
    max_threads: NonZeroUsize,
) -> Result<SHA256Hash, BatchValidationError> {
    batch.validate()?;

    let mut rest: &[u8] = batch.xdr.as_ref();
    let mut segments = Vec::with_capacity(batch.segment_bytes.len());
    for &segment_bytes in batch.segment_bytes.iter() {
        let (segment, after) = rest.split_at(segment_bytes as usize);
        segments.push(segment);
        rest = after;
    }

    // Each worker takes every `workers`-th segment, so that segments of
    // different sizes spread over the workers.
    let workers = max_threads.get().min(segments.len().max(1));
    let mut segment_hashes = vec![SHA256Hash::from([0; 32]); segments.len()];
    thread::scope(|scope| {
        let segments = &segments;
        let handles: Vec<_> = (0..workers)
            .map(|worker| {
                scope.spawn(move || {
                    let own = segments.iter().skip(worker).step_by(workers);
                    own.map(|segment| {
                        SHA256Hash::from(<[u8; 32]>::from(Sha256::digest(
                            segment,
                        )))
                    })
                    .collect::<Vec<_>>()
                })
            })
            .collect();
        for (worker, handle) in handles.into_iter().enumerate() {
            let hashes = handle.join().expect("a hashing worker panicked");
            let slots =
                segment_hashes.iter_mut().skip(worker).step_by(workers);
            for (slot, hash) in slots.zip(hashes) {
                *slot = hash;
            }
        }
    });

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
/// of the [`ProposalTxsCommit`] made from it. The two batches are hashed at
/// the same time, each by at most `max_threads` threads.
pub fn proposal_txs_hash(
    proposal_txs: &ProposalTxs,
    max_threads: NonZeroUsize,
) -> Result<ProposalTxsHash, BatchValidationError> {
    let (signed_hash_hash, nondeterministic_data_hash) =
        thread::scope(|scope| {
            let signed_hash = scope.spawn(|| {
                parallel_batch_hash(&proposal_txs.signed_hash, max_threads)
            });
            let data = parallel_batch_hash(
                &proposal_txs.nondeterministic_data,
                max_threads,
            );
            (signed_hash.join().expect("a hashing worker panicked"), data)
        });
    let commit = ProposalTxsCommit {
        ext: proposal_txs.ext.clone(),
        signed_hash_hash: signed_hash_hash?,
        nondeterministic_data_hash: nondeterministic_data_hash?,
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
