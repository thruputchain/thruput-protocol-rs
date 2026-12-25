//! The checks of replies and payloads, each against what its receiver asked
//! for or whom it came from.

use sha2::{Digest as _, Sha256};
use std::sync::Arc;
use thruput_coordinator::commitment::proposal_txs_hash;
use thruput_coordinator::{
    BlockHeight, CatchupBlock, CatchupSpan, ConsensusBasis,
    ConsensusValueHash, DisseminatedBasis, DogwoodRouting, DogwoodTreeNode,
    ExtensionPoint, MissingBlocks, MissingProposal, MissingTxs, ParallelBatch,
    ProposalTxs, RepairedBlocks, RepairedProposal, RepairedTxs, SHA256Hash,
    SignedTransaction, ValidatorID,
};
use xdrs::{Untrusted, VecM};

/// Why a check refused a value, with every cause, if it did.
fn outcome<T>(checked: anyhow::Result<T>) -> Result<(), String> {
    match checked {
        Ok(_) => Ok(()),
        Err(refused) => Err(format!("{refused:#}")),
    }
}

/// What `future` answers on a runtime with more than one worker.
fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap()
        .block_on(future)
}

fn refused(why: &str) -> Result<(), String> {
    Err(why.to_owned())
}

const WRONG_TXS: &str =
    "the transactions are not the ones the value commits to";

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
    let proposal_txs = Arc::new(ProposalTxs {
        ext: ExtensionPoint::_0,
        signed_hash: one(1).into(),
        nondeterministic_data: one(2).into(),
    });
    let mut basis: ConsensusBasis = zero();
    basis.value.proposal_header.block_height = height(blocks);
    basis.value.proposal_txs_hash =
        run(proposal_txs_hash(&proposal_txs)).unwrap();
    basis.proposal_txs = proposal_txs;
    basis
}

/// The transactions of `basis`, to change.
fn txs_mut(basis: &mut ConsensusBasis) -> &mut ProposalTxs {
    Arc::get_mut(&mut basis.proposal_txs).unwrap()
}

/// `basis` with transactions that its value does not commit to.
fn swapped(mut basis: ConsensusBasis) -> ConsensusBasis {
    txs_mut(&mut basis).signed_hash.xdr.0[0] ^= 1;
    basis
}

#[test]
fn a_disseminated_basis_holds_what_its_value_commits_to() {
    let check = |basis| {
        let basis = Arc::new(basis);
        let basis = Untrusted::new(DisseminatedBasis { basis });
        outcome(run(basis.validate_async(&())))
    };

    assert_eq!(check(basis(0)), Ok(()));
    assert_eq!(check(basis(-1)), refused("negative block height -1"));
    assert_eq!(check(swapped(basis(3))), refused(WRONG_TXS));

    // The height shows before the check, whatever the check would say.
    let unchecked = Untrusted::new(DisseminatedBasis {
        basis: Arc::new(swapped(basis(3))),
    });
    assert_eq!(unchecked.claims(), height(3));

    let mut miscounted = basis(3);
    txs_mut(&mut miscounted).signed_hash.segment_tokens.0[0] = 2;
    assert_eq!(
        check(miscounted),
        refused("2 transactions with nondeterministic data for 1")
    );

    let mut torn = basis(3);
    txs_mut(&mut torn).signed_hash.segment_bytes.0[0] = 5;
    assert_eq!(
        check(torn),
        refused(
            "byte length mismatch: segment_bytes sum to 5, xdr is 4 bytes"
        )
    );
}

#[test]
fn a_repaired_proposal_is_the_one_asked_for() {
    let request = |blocks, value_hash| MissingProposal {
        block_height: height(blocks),
        value_hash: ConsensusValueHash::new(value_hash),
    };
    let hash = sha256(&basis(3).value);
    let reply = |basis: Option<ConsensusBasis>| RepairedProposal {
        basis: basis.map(Arc::new),
    };
    let check = |reply, request: &MissingProposal| {
        outcome(run(Untrusted::new(reply).validate_async(request)))
    };

    assert_eq!(check(reply(Some(basis(3))), &request(3, hash)), Ok(()));
    assert_eq!(check(reply(None), &request(3, hash)), Ok(()));
    // The value asked for, but at another height than was asked for.
    assert_eq!(
        check(reply(Some(basis(3))), &request(4, hash)),
        refused("a value at height 3 where height 4 was asked for")
    );
    assert_eq!(
        check(
            reply(Some(basis(3))),
            &request(3, SHA256Hash::from([7; 32]))
        ),
        refused("the value is not the one asked for")
    );
    assert_eq!(
        check(reply(Some(swapped(basis(3)))), &request(3, hash)),
        refused(WRONG_TXS)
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
            consensus_basis: Arc::new(consensus_basis),
            signed_transactions: Arc::new(ParallelBatch::empty().into()),
        });
        let blocks = VecM(blocks.collect());
        let reply = Untrusted::new(RepairedBlocks { blocks });
        outcome(run(reply.validate_async(&request)))
    };

    assert_eq!(check(vec![]), Ok(()));
    assert_eq!(check(vec![basis(7), basis(2), basis(3)]), Ok(()));
    // A span ends before its upper height. The height is refused before the
    // basis is hashed.
    assert_eq!(
        check(vec![swapped(basis(2)), basis(4)]),
        refused("no span asked for height 4")
    );
    assert_eq!(
        check(vec![basis(2), swapped(basis(2))]),
        refused("two blocks at height 2")
    );
    assert_eq!(
        check(vec![basis(2), swapped(basis(3))]),
        refused(&format!("the block at height 3: {WRONG_TXS}"))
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
    let check = |txs| {
        let reply = Untrusted::new(RepairedTxs { txs: VecM(txs) });
        outcome(run(reply.validate_async(&request)))
    };

    assert_eq!(check(vec![first.clone(), second.clone()]), Ok(()));
    assert_eq!(
        check(vec![first.clone(), first.clone()]),
        refused("transaction 1 is not the one asked for")
    );
    assert_eq!(
        check(vec![first]),
        refused("1 transactions where 2 were asked for")
    );
}

#[test]
fn repaired_transactions_check_the_partial_last_job() {
    let mut txs = vec![zero::<SignedTransaction>(); 65];
    txs[64].tx.uniquifier.nonce += 1;
    let request = MissingTxs {
        signed_tx_hashes: VecM(txs.iter().map(sha256).collect()),
        consensus_value: basis(3).value,
    };
    let check = |txs| {
        let reply = Untrusted::new(RepairedTxs { txs: VecM(txs) });
        outcome(run(reply.validate_async(&request)))
    };
    assert_eq!(check(txs.clone()), Ok(()));
    txs[64].tx.uniquifier.nonce += 1;
    assert_eq!(
        check(txs),
        refused("transaction 64 is not the one asked for")
    );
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
        outcome(Untrusted::new(DogwoodRouting { routes }).validate(&vid(1)))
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
        let why = check(nodes).unwrap_err();
        assert!(why.starts_with("route 1 is not a tree"), "{name}: {why}");
    }
}

#[test]
fn a_reply_decodes_only_as_untrusted() {
    let bytes = xdrs::txs::encode(&RepairedProposal { basis: None }).unwrap();
    let reply: xdrs::Decoded<RepairedProposal> =
        xdrs::txs::decode(&bytes).unwrap();
    let _: Untrusted<RepairedProposal> = reply;
}
