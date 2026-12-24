use sha2::{Digest as _, Sha256};
use std::sync::Arc;
use thruput_coordinator::commitment::{
    parallel_batch_hash, proposal_txs_hash,
};
use thruput_coordinator::{
    BatchCommit, ExtensionPoint, ParallelBatch, ProposalTxs, SHA256Hash,
};
use thruput_xdr::domain_separator::PARALLEL_BATCH;

fn batch(tokens: &[u32], bytes: &[u32], xdr: &[u8]) -> ParallelBatch {
    ParallelBatch {
        segment_tokens: xdrs::VecM(tokens.to_vec()),
        segment_bytes: xdrs::VecM(bytes.to_vec()),
        xdr: xdrs::BytesM(xdr.to_vec()),
    }
}

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Shared with hogd's `Mempool.ParallelBatchHashGoldenVectors` and chuckd's
/// `TestHashParallelBatchVectors`.
#[tokio::test]
async fn parallel_batch_hash_golden_vectors() {
    let mut sizes = vec![300, 70000];
    sizes.resize(64, 1);
    let bytes: Vec<u8> = (0..70362u32).map(|j| (j % 251) as u8).collect();
    let tokens: Vec<u32> = (0..64).collect();
    let vectors = [
        (
            ParallelBatch::empty(),
            "e9d1ecea108605d061cb8dafb3962b43c9f966d0e0b56bb76a4fb90bb002bf0d",
        ),
        (
            batch(&[63, 300, 70000], &[1, 2, 3], &[1, 2, 3, 4, 5, 6]),
            "51e3895981614d635e2cedc69aae85c4e149063d2b05b8957cb2510084e86890",
        ),
        (
            batch(&tokens, &sizes, &bytes),
            "9fd6a1938f57794d14758368f5a6e7bfcc8290052231891d20ba9ec690f37a6d",
        ),
    ];
    for (batch, expected) in vectors {
        let hash = parallel_batch_hash(&Arc::new(batch)).await.unwrap();
        assert_eq!(hex(&hash), expected);
    }
}

/// Shared with hogd's `Mempool.ProposalTxsCompatibilityHashGoldenVector` and
/// chuckd's `TestHashProposalTxsFastCompatibilityVector`.
#[tokio::test]
async fn proposal_txs_hash_golden_vector() {
    let proposal_txs = ProposalTxs {
        ext: ExtensionPoint::_0,
        signed_hash: batch(
            &[1, 2],
            &[4, 8],
            &[0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3],
        )
        .into(),
        nondeterministic_data: batch(&[1], &[4], &[0xde, 0xad, 0xbe, 0xef])
            .into(),
    };
    let hash = proposal_txs_hash(&Arc::new(proposal_txs)).await.unwrap();
    assert_eq!(
        hex(&hash),
        "556af4478a82e4991f0e5942afce8b66e6834cb4ecf88265d8aca7485d2d3ea3"
    );
}

#[tokio::test]
async fn a_batch_whose_segments_do_not_add_up_has_no_hash() {
    let batch = batch(&[1, 1], &[4, 5], &[0; 8]);
    assert!(parallel_batch_hash(&Arc::new(batch)).await.is_err());
}

/// The definition of the hash, without tasks. The segments, of 0 to 900 kB,
/// are hashed several to a job, one to a job and in several pieces.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_hash_shared_among_tasks_is_the_defined_one() {
    let sizes: Vec<u32> = (0..90)
        .map(|i| [0, 7, 40_000, 65_536, 900_000][i % 5])
        .collect();
    let bytes: Vec<u8> = (0..sizes.iter().sum())
        .map(|j: u32| (j % 251) as u8)
        .collect();
    let mut rest = &bytes[..];
    let segment_hashes = sizes.iter().map(|&size| {
        let (segment, after) = rest.split_at(size as usize);
        rest = after;
        SHA256Hash::from(<[u8; 32]>::from(Sha256::digest(segment)))
    });
    let commit = BatchCommit {
        ext: ExtensionPoint::_0,
        segment_tokens: xdrs::VecM(vec![1; sizes.len()]),
        segment_bytes: xdrs::VecM(sizes.clone()),
        segment_hashes: xdrs::VecM(segment_hashes.collect()),
    };
    let expected = Sha256::new()
        .chain_update(PARALLEL_BATCH)
        .chain_update(xdrs::cxs::encode(&commit).unwrap())
        .finalize();

    let batch = Arc::new(batch(&vec![1; sizes.len()], &sizes, &bytes));
    let hash = parallel_batch_hash(&batch).await.unwrap();
    assert_eq!(*hash, <[u8; 32]>::from(expected));
    assert_eq!(Arc::strong_count(&batch), 1, "a task still holds the batch");
}

/// On a runtime of one thread, another task runs while a batch is hashed,
/// even one whose bytes are all in one segment.
#[tokio::test]
async fn hashing_lets_other_tasks_run() {
    const BYTES: u32 = 8 << 20;
    let batch = Arc::new(batch(&[1], &[BYTES], &vec![0; BYTES as usize]));
    let turns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let other = tokio::spawn({
        let turns = Arc::clone(&turns);
        async move {
            loop {
                turns.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tokio::task::yield_now().await;
            }
        }
    });
    parallel_batch_hash(&batch).await.unwrap();
    other.abort();
    assert!(turns.load(std::sync::atomic::Ordering::Relaxed) > 100);
}
