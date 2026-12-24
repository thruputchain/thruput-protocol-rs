//! The hashes that commit to a block's transactions: that of a
//! [`ParallelBatch`], and the [`ProposalTxsHash`] of a [`ProposalTxs`]. Both
//! hash segments in Tokio tasks. Each task takes another job as soon as
//! it finishes one. A running job occupies its runtime worker until done.

use crate::{
    BatchCommit, ExtensionPoint, ParallelBatch, ProposalTxs,
    ProposalTxsCommit, ProposalTxsHash, SHA256Hash,
};
use anyhow::Context as _;
use sha2::{Digest as _, Sha256};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use thruput_xdr::domain_separator::{PARALLEL_BATCH, PROPOSAL_TXS};
use tokio::runtime::Handle;
use tokio::task::JoinSet;
use xdrs::VecM;

/// Group small segments to share the work across runtime workers.
const JOB_BYTES: usize = 64 * 1024;
/// What a segment costs to hash besides its bytes, in bytes to hash.
const SEGMENT_OVERHEAD: usize = 64;

/// Run up to one task per runtime worker and return results in job order.
/// On success every task has released `job`. Dropping the caller stops
/// running tasks at the next job boundary.
pub(crate) async fn map<T, F>(jobs: usize, job: F) -> anyhow::Result<Vec<T>>
where
    T: Send + 'static,
    F: Fn(usize) -> T + Send + Sync + 'static,
{
    if jobs <= 1 {
        return Ok((0..jobs).map(job).collect());
    }
    // Aborting the JoinSet alone cannot interrupt a task in synchronous
    // code. Only the parent holds a strong reference to this marker.
    let active = Arc::new(());
    let shared = Arc::new((AtomicUsize::new(0), job));
    let mut tasks = JoinSet::new();
    for _ in 0..jobs.min(Handle::current().metrics().num_workers()) {
        let active = Arc::downgrade(&active);
        let shared = Arc::clone(&shared);
        tasks.spawn(async move {
            let (next, job) = &*shared;
            let mut done = Vec::new();
            while active.strong_count() != 0 {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= jobs {
                    break;
                }
                done.push((index, job(index)));
            }
            drop(shared);
            done
        });
    }
    drop(shared);

    let mut results = Vec::with_capacity(jobs);
    while let Some(done) = tasks.join_next().await {
        match done {
            Ok(done) => results.extend(done),
            Err(error) if error.is_panic() => {
                std::panic::resume_unwind(error.into_panic())
            }
            // A caller using Handle::block_on can outlive the runtime.
            Err(error) => return Err(error).context("hashing task cancelled"),
        }
    }
    results.sort_unstable_by_key(|(index, _)| *index);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

/// Consecutive segments of a batch, which one job hashes: either several of
/// at most [`JOB_BYTES`] in all, or one of any size.
struct Run {
    /// Which of the batches.
    batch: usize,
    /// Where each segment lies in the batch's bytes.
    segments: Vec<Range<usize>>,
}

/// Appends the runs of `batch`, the batch at `index`, if its segments add up
/// to its bytes.
fn push_runs(
    runs: &mut Vec<Run>,
    index: usize,
    batch: &ParallelBatch,
) -> anyhow::Result<()> {
    batch.validate()?;
    let mut segments = Vec::new();
    let mut cost = 0;
    let mut start = 0;
    for &segment_bytes in batch.segment_bytes.iter() {
        let segment_bytes = segment_bytes as usize;
        let segment_cost = segment_bytes + SEGMENT_OVERHEAD;
        if cost + segment_cost > JOB_BYTES && !segments.is_empty() {
            let segments = std::mem::take(&mut segments);
            runs.push(Run {
                batch: index,
                segments,
            });
            cost = 0;
        }
        cost += segment_cost;
        segments.push(start..start + segment_bytes);
        start += segment_bytes;
    }
    if !segments.is_empty() {
        runs.push(Run {
            batch: index,
            segments,
        });
    }
    Ok(())
}

/// The hash that commits to each of the batches that `batches` finds in
/// `owner` (see [`parallel_batch_hash`]). On success no task holds `owner`.
async fn batch_hashes<O, B, const N: usize>(
    owner: &Arc<O>,
    batches: B,
) -> anyhow::Result<[SHA256Hash; N]>
where
    O: Send + Sync + 'static,
    B: Fn(&O) -> [&ParallelBatch; N] + Clone + Send + Sync + 'static,
{
    // The batches hash as one, so that the tasks share all of the work.
    let mut runs = Vec::new();
    for (index, batch) in batches(owner).into_iter().enumerate() {
        push_runs(&mut runs, index, batch)?;
    }
    let hashed = {
        let (owner, batches) = (Arc::clone(owner), batches.clone());
        map(runs.len(), move |index| {
            let run = &runs[index];
            let bytes: &[u8] = batches(&owner)[run.batch].xdr.as_ref();
            run.segments
                .iter()
                .map(|segment| {
                    let hash = Sha256::digest(&bytes[segment.clone()]);
                    SHA256Hash::from(<[u8; 32]>::from(hash))
                })
                .collect::<Vec<_>>()
        })
        .await?
    };

    // Jobs are in batch order, so each batch takes its own prefix.
    let mut hashes = hashed.into_iter().flatten();
    Ok(batches(owner).map(|batch| {
        let commit = BatchCommit {
            ext: ExtensionPoint::_0,
            segment_tokens: batch.segment_tokens.clone(),
            segment_bytes: batch.segment_bytes.clone(),
            segment_hashes: VecM(
                hashes.by_ref().take(batch.segments()).collect(),
            ),
        };
        SHA256Hash::from(separated_hash(PARALLEL_BATCH, &commit))
    }))
}

/// The hash that commits to `batch`:
///
/// ```text
/// sha256(cxs(DomainSeparator("ParallelBatch")) || cxs(BatchCommit))
/// ```
///
/// of the [`BatchCommit`] made from it. Fails if the segments do not
/// add up to the batch's bytes or the runtime cancels a hashing task.
pub async fn parallel_batch_hash(
    batch: &Arc<ParallelBatch>,
) -> anyhow::Result<SHA256Hash> {
    let [hash] = batch_hashes(batch, |batch| [batch]).await?;
    Ok(hash)
}

/// The hash that a consensus value commits to `proposal_txs` with:
///
/// ```text
/// sha256(cxs(DomainSeparator("ProposalTxs")) || cxs(ProposalTxsCommit))
/// ```
///
/// of the [`ProposalTxsCommit`] made from it. Fails if either batch is
/// invalid or the runtime cancels a hashing task.
pub async fn proposal_txs_hash(
    proposal_txs: &Arc<ProposalTxs>,
) -> anyhow::Result<ProposalTxsHash> {
    proposal_txs_hash_in(proposal_txs, |proposal_txs| proposal_txs).await
}

/// The [`proposal_txs_hash`] of the `ProposalTxs` that `find` finds in
/// `owner`. On success no task holds `owner`.
pub(crate) async fn proposal_txs_hash_in<O, F>(
    owner: &Arc<O>,
    find: F,
) -> anyhow::Result<ProposalTxsHash>
where
    O: Send + Sync + 'static,
    F: Fn(&O) -> &ProposalTxs + Clone + Send + Sync + 'static,
{
    let ext = find(owner).ext.clone();
    let [signed_hash_hash, nondeterministic_data_hash] =
        batch_hashes(owner, move |owner: &O| {
            let txs = find(owner);
            [&*txs.signed_hash, &*txs.nondeterministic_data]
        })
        .await?;
    let commit = ProposalTxsCommit {
        ext,
        signed_hash_hash,
        nondeterministic_data_hash,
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
