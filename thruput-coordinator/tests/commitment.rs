use std::num::NonZeroUsize;
use thruput_coordinator::commitment::{
    parallel_batch_hash, proposal_txs_hash,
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
/// `TestHashParallelBatchVectors`. The 64 segments of the last batch differ
/// in size and outnumber the threads, however many there are.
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
        for threads in [1, 3, 20] {
            let threads = NonZeroUsize::new(threads).unwrap();
            let hash = parallel_batch_hash(&batch, threads).unwrap();
            assert_eq!(hex(&hash), expected);
        }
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
    let hash = proposal_txs_hash(&proposal_txs, NonZeroUsize::MIN).unwrap();
    assert_eq!(
        hex(&hash),
        "556af4478a82e4991f0e5942afce8b66e6834cb4ecf88265d8aca7485d2d3ea3"
    );
}

#[test]
fn a_batch_whose_segments_do_not_add_up_has_no_hash() {
    let batch = batch(&[1, 1], &[4, 5], &[0; 8]);
    assert!(parallel_batch_hash(&batch, NonZeroUsize::MIN).is_err());
}
