//! The hashes that commit to a block's transactions: that of a
//! [`ParallelBatch`], and the [`ProposalTxsHash`] of a [`ProposalTxs`]. Both
//! spread their work over the threads that the caller lends ([`Workers`]),
//! and start none of their own.

use crate::{
    BatchCommit, BatchValidationError, ExtensionPoint, ParallelBatch,
    ProposalTxs, ProposalTxsCommit, ProposalTxsHash, SHA256Hash,
};
use sha2::{Digest as _, Sha256};
use std::sync::OnceLock;
use thruput_xdr::domain_separator::{PARALLEL_BATCH, PROPOSAL_TXS};
use xdrs::VecM;

/// Threads that a caller lends for the length of a call.
pub trait Workers {
    /// Calls `job` once with each index below `jobs`, on any threads, the
    /// calling one included, and returns once every call has.
    fn run(&self, jobs: usize, job: &(dyn Fn(usize) + Sync));
}

/// Lends no thread but the calling one.
#[derive(Debug, Clone, Copy, Default)]
pub struct CallingThread;

impl Workers for CallingThread {
    fn run(&self, jobs: usize, job: &(dyn Fn(usize) + Sync)) {
        (0..jobs).for_each(job);
    }
}

/// `f` of each item, in order, computed by `workers`.
pub(crate) fn map<I: Sync, T: Send + Sync>(
    workers: &dyn Workers,
    items: &[I],
    f: impl Fn(&I) -> T + Sync,
) -> Vec<T> {
    let mut results = Vec::new();
    results.resize_with(items.len(), OnceLock::new);
    workers.run(items.len(), &|index| {
        results[index].get_or_init(|| f(&items[index]));
    });
    // An index the workers left out is computed here, so that no answer
    // depends on how they were implemented.
    let results = results.into_iter().zip(items);
    results
        .map(|(result, item)| result.into_inner().unwrap_or_else(|| f(item)))
        .collect()
}

/// The least work worth handing to another thread, in bytes to hash.
const JOB_BYTES: usize = 256 * 1024;
/// What a segment costs to hash besides its bytes, in bytes to hash.
const SEGMENT_OVERHEAD: usize = 64;

/// The segments of `batch`, in order, if they add up to its bytes.
fn segments(
    batch: &ParallelBatch,
) -> Result<Vec<&[u8]>, BatchValidationError> {
    batch.validate()?;
    let mut rest: &[u8] = batch.xdr.as_ref();
    let mut segments = Vec::with_capacity(batch.segment_bytes.len());
    for &segment_bytes in batch.segment_bytes.iter() {
        let (segment, after) = rest.split_at(segment_bytes as usize);
        segments.push(segment);
        rest = after;
    }
    Ok(segments)
}

/// The hash of each of `segments`, in order.
fn segment_hashes(
    segments: &[&[u8]],
    workers: &dyn Workers,
) -> Vec<SHA256Hash> {
    // Runs of segments, each worth a job.
    let mut jobs = Vec::new();
    let mut rest = segments;
    while !rest.is_empty() {
        let mut bytes = 0;
        let last = rest.iter().position(|segment| {
            bytes += segment.len() + SEGMENT_OVERHEAD;
            bytes >= JOB_BYTES
        });
        let (job, after) = rest.split_at(last.map_or(rest.len(), |i| i + 1));
        jobs.push(job);
        rest = after;
    }
    let hashes = map(workers, &jobs, |job| {
        job.iter()
            .map(|segment| {
                SHA256Hash::from(<[u8; 32]>::from(Sha256::digest(segment)))
            })
            .collect::<Vec<_>>()
    });
    hashes.concat()
}

/// The hash of the [`BatchCommit`] made from `batch` and the hashes of its
/// segments.
fn batch_commit_hash(
    batch: &ParallelBatch,
    segment_hashes: Vec<SHA256Hash>,
) -> SHA256Hash {
    let commit = BatchCommit {
        ext: ExtensionPoint::_0,
        segment_tokens: batch.segment_tokens.clone(),
        segment_bytes: batch.segment_bytes.clone(),
        segment_hashes: VecM(segment_hashes),
    };
    SHA256Hash::from(separated_hash(PARALLEL_BATCH, &commit))
}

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
    workers: &dyn Workers,
) -> Result<SHA256Hash, BatchValidationError> {
    let hashes = segment_hashes(&segments(batch)?, workers);
    Ok(batch_commit_hash(batch, hashes))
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
    workers: &dyn Workers,
) -> Result<ProposalTxsHash, BatchValidationError> {
    let txs = &proposal_txs.signed_hash;
    let data = &proposal_txs.nondeterministic_data;
    // The two batches hash as one, so that the workers share all of it.
    let mut both = segments(txs)?;
    let txs_segments = both.len();
    both.extend(segments(data)?);
    let mut txs_hashes = segment_hashes(&both, workers);
    let data_hashes = txs_hashes.split_off(txs_segments);

    let commit = ProposalTxsCommit {
        ext: proposal_txs.ext.clone(),
        signed_hash_hash: batch_commit_hash(txs, txs_hashes),
        nondeterministic_data_hash: batch_commit_hash(data, data_hashes),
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
