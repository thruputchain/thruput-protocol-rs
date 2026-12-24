//! The hashes that commit to a block's transactions: that of a
//! [`ParallelBatch`], and the [`ProposalTxsHash`] of a [`ProposalTxs`]. Both
//! hash a batch's segments in Tokio tasks, one for each worker of the
//! runtime. The workers yield between pieces of at most 64 KiB. The parent
//! also yields while encoding and hashing a large batch commitment.

use crate::{
    BatchValidationError, ExtensionPoint, ParallelBatch, ProposalTxs,
    ProposalTxsCommit, ProposalTxsHash, SHA256Hash,
};
use sha2::{Digest as _, Sha256};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use thruput_xdr::domain_separator::{PARALLEL_BATCH, PROPOSAL_TXS};
use tokio::runtime::Handle;
use tokio::task::{JoinSet, yield_now};
use xdrs::WriteXDR;
use xdrs::cxs::buf_writer::BufWriter;

/// The most bytes in one piece of a hash.
pub(crate) const PIECE_BYTES: usize = 64 * 1024;
/// What a segment costs to hash besides its bytes, in bytes to hash.
const SEGMENT_OVERHEAD: usize = 64;
/// The largest field we stream is a 32-byte hash. Charge one slot for
/// each smaller integer too, to bound the work for one-byte counts.
const ITEMS_PER_PIECE: usize = PIECE_BYTES / 32;

/// Why a commitment could not be computed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HashError {
    /// The segment metadata does not describe the batch.
    #[error(transparent)]
    InvalidBatch(#[from] BatchValidationError),
    /// The runtime stopped a hashing task before it finished.
    #[error("hashing task cancelled")]
    WorkerCancelled,
}

/// What `job` answers for each index below `jobs`, in order. The jobs run in
/// tasks, one for each worker of the runtime, and a task yields after each
/// job. On success all tasks have released `job`. Dropping the future
/// aborts any outstanding tasks.
pub(crate) async fn map<T, F, R>(
    jobs: usize,
    job: F,
) -> Result<Vec<T>, HashError>
where
    T: Send + 'static,
    F: Fn(usize) -> R + Send + Sync + 'static,
    R: Future<Output = T> + Send,
{
    if jobs <= 1 {
        // Not worth a task.
        return Ok(match jobs {
            0 => Vec::new(),
            _ => vec![job(0).await],
        });
    }
    let shared = Arc::new((AtomicUsize::new(0), job));
    let mut tasks = JoinSet::new();
    for _ in 0..jobs.min(Handle::current().metrics().num_workers()) {
        let shared = Arc::clone(&shared);
        tasks.spawn(async move {
            let (next, job) = &*shared;
            let mut done = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= jobs {
                    break;
                }
                done.push((index, job(index).await));
                yield_now().await;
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
            Err(_) => return Err(HashError::WorkerCancelled),
        }
    }
    results.sort_unstable_by_key(|(index, _)| *index);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

/// Consecutive segments of a batch, which one job hashes: either several of
/// at most [`PIECE_BYTES`] in all, or one of any size.
struct Run {
    /// Which of the batches.
    batch: usize,
    /// Where each segment lies in the batch's bytes.
    segments: Vec<Range<usize>>,
}

/// Appends the runs of `batch`, the batch at `index`, if its segments add up
/// to its bytes.
async fn push_runs(
    runs: &mut Vec<Run>,
    index: usize,
    batch: &ParallelBatch,
) -> Result<(), BatchValidationError> {
    batch.validate()?;
    let mut segments = Vec::new();
    let mut cost = 0;
    let mut start = 0;
    for (i, &segment_bytes) in batch.segment_bytes.iter().enumerate() {
        if i > 0 && i.is_multiple_of(ITEMS_PER_PIECE) {
            yield_now().await;
        }
        let segment_bytes = segment_bytes as usize;
        let segment_cost = segment_bytes + SEGMENT_OVERHEAD;
        if cost + segment_cost > PIECE_BYTES && !segments.is_empty() {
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
) -> Result<[SHA256Hash; N], HashError>
where
    O: Send + Sync + 'static,
    B: Fn(&O) -> [&ParallelBatch; N] + Clone + Send + Sync + 'static,
{
    // The batches hash as one, so that the tasks share all of the work.
    let mut runs = Vec::new();
    for (index, batch) in batches(owner).into_iter().enumerate() {
        push_runs(&mut runs, index, batch).await?;
    }
    let hashed = {
        let runs = Arc::new(runs);
        let (owner, batches) = (Arc::clone(owner), batches.clone());
        map(runs.len(), move |index| {
            let (owner, batches, runs) =
                (Arc::clone(&owner), batches.clone(), Arc::clone(&runs));
            async move {
                let run = &runs[index];
                let bytes: &[u8] = batches(&owner)[run.batch].xdr.as_ref();
                let mut hashes = Vec::with_capacity(run.segments.len());
                for segment in &run.segments {
                    hashes.push(hash_bytes(&bytes[segment.clone()]).await);
                }
                hashes
            }
        })
        .await?
    };

    // Runs and their results are in batch order. Consume the hashes in
    // place, without copying them into a second block-sized allocation.
    let mut hashes = hashed.into_iter().flatten();
    let mut result = [SHA256Hash::default(); N];
    for (out, batch) in result.iter_mut().zip(batches(owner)) {
        *out = batch_commit_hash(batch, &mut hashes).await;
    }
    debug_assert!(hashes.next().is_none());
    Ok(result)
}

/// Stream the CXS fields of [`crate::BatchCommit`] in declaration order.
/// Each array has the same length, encoded once before its elements.
async fn batch_commit_hash(
    batch: &ParallelBatch,
    hashes: &mut impl Iterator<Item = SHA256Hash>,
) -> SHA256Hash {
    let mut commit = BatchHasher {
        hasher: Sha256::new().chain_update(PARALLEL_BATCH),
        piece: BufWriter::new(),
        items: 0,
    };
    let count = u32::try_from(batch.segments()).expect("XDR array length");
    commit.write(&ExtensionPoint::_0).await;
    for counts in [&batch.segment_tokens, &batch.segment_bytes] {
        commit.write(&count).await;
        for value in counts.iter() {
            commit.write(value).await;
        }
    }
    commit.write(&count).await;
    for _ in 0..count {
        commit
            .write(&hashes.next().expect("one hash per segment"))
            .await;
    }
    SHA256Hash::from(<[u8; 32]>::from(
        commit.hasher.chain_update(commit.piece.as_ref()).finalize(),
    ))
}

struct BatchHasher {
    hasher: Sha256,
    piece: BufWriter,
    items: usize,
}

impl BatchHasher {
    async fn write(&mut self, value: &impl WriteXDR) {
        if self.items == ITEMS_PER_PIECE {
            self.hasher.update(self.piece.as_ref());
            self.piece.clear();
            self.items = 0;
            yield_now().await;
        }
        value
            .write_xdr(&mut self.piece)
            .expect("a commitment field encodes");
        self.items += 1;
    }
}

/// The SHA-256 hash of `bytes`, whose number a peer chooses. Yields after
/// every [`PIECE_BYTES`].
pub(crate) async fn hash_bytes(bytes: &[u8]) -> SHA256Hash {
    let mut hasher = Sha256::new();
    for (index, piece) in bytes.chunks(PIECE_BYTES).enumerate() {
        if index > 0 {
            yield_now().await;
        }
        hasher.update(piece);
    }
    SHA256Hash::from(<[u8; 32]>::from(hasher.finalize()))
}

/// The hash that commits to `batch`:
///
/// ```text
/// sha256(cxs(DomainSeparator("ParallelBatch")) || cxs(BatchCommit))
/// ```
///
/// of the [`crate::BatchCommit`] made from it. Fails if the segments do not
/// add up to the batch's bytes or the runtime cancels a hashing task.
pub async fn parallel_batch_hash(
    batch: &Arc<ParallelBatch>,
) -> Result<SHA256Hash, HashError> {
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
) -> Result<ProposalTxsHash, HashError> {
    proposal_txs_hash_in(proposal_txs, |proposal_txs| proposal_txs).await
}

/// The [`proposal_txs_hash`] of the `ProposalTxs` that `find` finds in
/// `owner`. On success no task holds `owner`.
pub(crate) async fn proposal_txs_hash_in<O, F>(
    owner: &Arc<O>,
    find: F,
) -> Result<ProposalTxsHash, HashError>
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
