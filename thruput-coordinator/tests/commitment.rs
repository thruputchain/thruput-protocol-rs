use thruput_coordinator::commitment::{
    CallingThread, Workers, parallel_batch_hash, proposal_txs_hash,
};
use thruput_coordinator::{ExtensionPoint, ParallelBatch, ProposalTxs};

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
#[test]
fn parallel_batch_hash_golden_vectors() {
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
        let hash = parallel_batch_hash(&batch, &CallingThread).unwrap();
        assert_eq!(hex(&hash), expected);
    }
}

/// Shared with hogd's `Mempool.ProposalTxsCompatibilityHashGoldenVector` and
/// chuckd's `TestHashProposalTxsFastCompatibilityVector`.
#[test]
fn proposal_txs_hash_golden_vector() {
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
    let hash = proposal_txs_hash(&proposal_txs, &CallingThread).unwrap();
    assert_eq!(
        hex(&hash),
        "556af4478a82e4991f0e5942afce8b66e6834cb4ecf88265d8aca7485d2d3ea3"
    );
}

#[test]
fn a_batch_whose_segments_do_not_add_up_has_no_hash() {
    let batch = batch(&[1, 1], &[4, 5], &[0; 8]);
    assert!(parallel_batch_hash(&batch, &CallingThread).is_err());
}

/// Runs every job on a thread of its own, but the last.
struct AllButTheLast;

impl Workers for AllButTheLast {
    fn run(&self, jobs: usize, job: &(dyn Fn(usize) + Sync)) {
        std::thread::scope(|scope| {
            for index in 0..jobs.saturating_sub(1) {
                scope.spawn(move || job(index));
            }
        });
    }
}

/// The segments, 0 to 299 kB each, make several jobs, of one segment and of
/// many. A job that the workers leave out does not change the hash.
#[test]
fn a_hash_does_not_depend_on_the_workers() {
    let sizes: Vec<u32> = (0..60).map(|i| i % 4 * i % 7 * 50_000).collect();
    let bytes: Vec<u8> = (0..sizes.iter().sum())
        .map(|j: u32| (j % 251) as u8)
        .collect();
    let new_batch = || batch(&vec![1; sizes.len()], &sizes, &bytes);
    let batch = new_batch();
    let alone = parallel_batch_hash(&batch, &CallingThread).unwrap();
    assert_eq!(parallel_batch_hash(&batch, &AllButTheLast), Ok(alone));

    let proposal_txs = ProposalTxs {
        ext: ExtensionPoint::_0,
        signed_hash: new_batch().into(),
        nondeterministic_data: batch.into(),
    };
    let alone = proposal_txs_hash(&proposal_txs, &CallingThread).unwrap();
    assert_eq!(proposal_txs_hash(&proposal_txs, &AllButTheLast), Ok(alone));
}
