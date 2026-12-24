//! The checks of replies and payloads, each against what its receiver asked
//! for or whom it came from.

use sha2::{Digest as _, Sha256};
use std::num::NonZeroUsize;
use thruput_coordinator::check::{
    BasisRefused, BlocksRefused, InvalidRoute, ProposalRefused, SlotMismatch,
    TxsRefused,
};
use thruput_coordinator::commitment::proposal_txs_hash;
use thruput_coordinator::{
    BlockHeight, BristleconeEnvelope, CatchupBlock, CatchupSpan,
    ConsensusBasis, ConsensusValueHash, DisseminatedBasis, DogwoodRouting,
    DogwoodTreeNode, MissingBlocks, MissingProposal, MissingSlot, MissingTxs,
    ParallelBatch, RepairedBlocks, RepairedProposal, RepairedSlot,
    RepairedTxs, SHA256Hash, SignedTransaction, SubmittedTransactions,
    ValidatorID,
};
use xdrs::{Untrusted, Validate, VecM};

fn check<T: Validate>(value: T, ctx: &T::Context<'_>) -> Result<(), T::Error> {
    Untrusted::new(value).validate(ctx).map(|_| ())
}

/// The all-zero `T`.
fn zero<T: for<'r> xdrs::ReadXDR<'r>>() -> T {
    let mut reader = xdrs::txs::buf_reader::BufReader::new(&[0; 4096]);
    xdrs::read_xdr(&mut reader).unwrap()
}

fn sha256<T: xdrs::WriteXDR>(value: &T) -> SHA256Hash {
    let bytes = xdrs::txs::encode(value).unwrap();
    SHA256Hash::from(<[u8; 32]>::from(Sha256::digest(bytes)))
}

fn height(blocks: i64) -> BlockHeight {
    BlockHeight::from_blocks(blocks)
}

/// A valid basis at `blocks`, of one transaction.
fn basis(blocks: i64) -> ConsensusBasis {
    let one = |byte| ParallelBatch {
        segment_tokens: VecM(vec![1]),
        segment_bytes: VecM(vec![4]),
        xdr: xdrs::BytesM(vec![byte; 4]),
    };
    let mut basis: ConsensusBasis = zero();
    basis.value.proposal_header.block_height = height(blocks);
    basis.proposal_txs.signed_hash = one(1).into();
    basis.proposal_txs.nondeterministic_data = one(2).into();
    basis.value.proposal_txs_hash =
        proposal_txs_hash(&basis.proposal_txs, NonZeroUsize::MIN).unwrap();
    basis
}

/// `basis` with transactions that its value does not commit to.
fn swapped(mut basis: ConsensusBasis) -> ConsensusBasis {
    basis.proposal_txs.signed_hash.xdr.0[0] ^= 1;
    basis
}

#[test]
fn a_disseminated_basis_holds_what_its_value_commits_to() {
    let check = |basis| check(DisseminatedBasis { basis }, &());

    assert_eq!(check(basis(0)), Ok(()));
    assert_eq!(check(basis(-1)), Err(BasisRefused::InvalidHeight));
    assert_eq!(check(swapped(basis(3))), Err(BasisRefused::HashMismatch));

    let mut miscounted = basis(3);
    miscounted.proposal_txs.signed_hash.segment_tokens.0[0] = 2;
    assert_eq!(
        check(miscounted),
        Err(BasisRefused::CountMismatch { txs: 2, data: 1 })
    );

    let mut torn = basis(3);
    torn.proposal_txs.signed_hash.segment_bytes.0[0] = 5;
    assert!(matches!(check(torn), Err(BasisRefused::Batch(_))));
}

#[test]
fn a_repaired_proposal_is_the_one_asked_for() {
    let request = |blocks, value_hash| MissingProposal {
        block_height: height(blocks),
        value_hash: ConsensusValueHash::new(value_hash),
    };
    let hash = sha256(&basis(3).value);
    let reply = |basis| RepairedProposal { basis };

    assert_eq!(check(reply(Some(basis(3))), &request(3, hash)), Ok(()));
    assert_eq!(check(reply(None), &request(3, hash)), Ok(()));
    // The value asked for, but at another height than was asked for.
    assert_eq!(
        check(reply(Some(basis(3))), &request(4, hash)),
        Err(ProposalRefused::HeightMismatch {
            asked: height(4),
            found: height(3)
        })
    );
    assert_eq!(
        check(
            reply(Some(basis(3))),
            &request(3, SHA256Hash::from([7; 32]))
        ),
        Err(ProposalRefused::ValueMismatch)
    );
    assert_eq!(
        check(reply(Some(swapped(basis(3)))), &request(3, hash)),
        Err(ProposalRefused::Basis(BasisRefused::HashMismatch))
    );
}

#[test]
fn repaired_blocks_are_at_distinct_heights_asked_for() {
    let span = |from, to| CatchupSpan {
        from_block_height: height(from),
        to_block_height: height(to),
    };
    let request = MissingBlocks {
        spans: VecM(vec![span(2, 4), span(7, 8)]),
    };
    let check = |bases: Vec<ConsensusBasis>| {
        let blocks = bases.into_iter().map(|consensus_basis| CatchupBlock {
            consensus_basis,
            signed_transactions: ParallelBatch::empty().into(),
        });
        let blocks = VecM(blocks.collect());
        check(RepairedBlocks { blocks }, &request)
    };

    assert_eq!(check(vec![]), Ok(()));
    assert_eq!(check(vec![basis(7), basis(2), basis(3)]), Ok(()));
    // A span ends before its upper height. The height is refused before the
    // basis is hashed.
    assert_eq!(
        check(vec![swapped(basis(2)), basis(4)]),
        Err(BlocksRefused::NotRequested { height: height(4) })
    );
    assert_eq!(
        check(vec![basis(2), swapped(basis(2))]),
        Err(BlocksRefused::Repeated { height: height(2) })
    );
    assert_eq!(
        check(vec![basis(2), swapped(basis(3))]),
        Err(BlocksRefused::Basis {
            height: height(3),
            refused: BasisRefused::HashMismatch
        })
    );
}

#[test]
fn repaired_transactions_are_the_ones_asked_for_in_order() {
    let first: SignedTransaction = zero();
    let mut second = first.clone();
    second.tx.uniquifier.nonce += 1;
    let request = MissingTxs {
        signed_tx_hashes: VecM(vec![sha256(&first), sha256(&second)]),
        consensus_value: basis(3).value,
    };
    let check = |txs| check(RepairedTxs { txs: VecM(txs) }, &request);

    assert_eq!(check(vec![first.clone(), second.clone()]), Ok(()));
    assert_eq!(
        check(vec![first.clone(), first.clone()]),
        Err(TxsRefused::HashMismatch { index: 1 })
    );
    assert_eq!(
        check(vec![first]),
        Err(TxsRefused::CountMismatch { asked: 2, found: 1 })
    );
}

#[test]
fn a_repaired_slot_holds_only_the_slot_asked_for() {
    let check = |claimed: &[i64], slot| {
        let envelopes = claimed.iter().map(|&slot| {
            let mut envelope = BristleconeEnvelope {
                note: zero(),
                signature: zero(),
            };
            envelope.note.slot = slot;
            Untrusted::new(envelope)
        });
        let envelopes = VecM(envelopes.collect());
        check(RepairedSlot { envelopes }, &MissingSlot { slot })
    };

    assert_eq!(check(&[5, 5], 5), Ok(()));
    assert_eq!(check(&[5, 6], 5), Err(SlotMismatch { asked: 5, found: 6 }));
    assert_eq!(
        check(&[-1], u64::MAX),
        Err(SlotMismatch {
            asked: u64::MAX,
            found: -1
        })
    );
}

#[test]
fn submitted_transactions_have_segments_that_add_up() {
    let check = |segment_bytes| {
        let batch = ParallelBatch {
            segment_tokens: VecM(vec![1]),
            segment_bytes: VecM(vec![segment_bytes]),
            xdr: xdrs::BytesM(vec![0; 4]),
        };
        let transactions = batch.into();
        check(SubmittedTransactions { transactions }, &())
    };
    assert!(check(4).is_ok());
    assert!(check(8).is_err());
}

#[test]
fn a_routing_message_holds_trees_rooted_at_its_source() {
    let vid = |byte| ValidatorID::from([byte; 32]);
    let route = |nodes: &[(u8, u32)]| {
        VecM(
            nodes
                .iter()
                .map(|&(node, num_children)| DogwoodTreeNode {
                    node: vid(node),
                    num_children,
                })
                .collect(),
        )
    };
    let tree: &[(u8, u32)] = &[(1, 2), (2, 1), (4, 0), (3, 0)];
    let check = |nodes: &[(u8, u32)]| {
        let routes = VecM(vec![route(tree), route(nodes)]);
        check(DogwoodRouting { routes }, &vid(1))
    };

    assert_eq!(check(&[(1, 0)]), Ok(()));
    let invalid: &[(&str, &[(u8, u32)])] = &[
        ("empty", &[]),
        ("rooted elsewhere", &[(2, 0)]),
        ("a validator twice", &[(1, 1), (1, 0)]),
        ("a child missing", &[(1, 2), (2, 0)]),
        ("a node left over", &[(1, 1), (2, 0), (3, 0)]),
        (
            "more children than a u32 of nodes",
            &[(1, u32::MAX), (2, u32::MAX)],
        ),
    ];
    for (name, nodes) in invalid {
        assert_eq!(check(nodes), Err(InvalidRoute { index: 1 }), "{name}");
    }
}

/// None of what a peer sends decodes to anything but `Untrusted`.
#[test]
fn a_reply_decodes_only_as_untrusted() {
    let bytes = xdrs::txs::encode(&RepairedProposal { basis: None }).unwrap();
    let reply: xdrs::Decoded<RepairedProposal> =
        xdrs::txs::decode(&bytes).unwrap();
    let _: Untrusted<RepairedProposal> = reply;
}
