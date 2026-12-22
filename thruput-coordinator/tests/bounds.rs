use thruput_coordinator::{
    BlockHeight, ConsensusValue, ExtensionPoint, ProposalHeader, SHA256Hash,
    TimePoint, Upgrade, kBristleconeMaxValueBytes,
};

/// A `ConsensusValue` with every upgrade at its largest: its other fields have
/// fixed sizes, so no value encodes larger.
fn largest_consensus_value() -> ConsensusValue {
    let hash = SHA256Hash::from([0xff; 32]);
    let upgrade = Upgrade::try_from(vec![0xff; 128]).unwrap();
    ConsensusValue {
        protocol: 0.into(),
        ext: ExtensionPoint::_0,
        prev_hash: hash.into(),
        proposal_header: ProposalHeader {
            ext: ExtensionPoint::_0,
            network_hash: hash.into(),
            config_hash: hash.into(),
            proposer: [0xff; 32].into(),
            block_timepoint: TimePoint::UNIX_EPOCH,
            block_height: BlockHeight::from_blocks(0),
            txs_hash: hash.into(),
            storage_hash: hash.into(),
            events_hash: hash.into(),
            outbound_hash: hash.into(),
        },
        proposal_txs_hash: hash.into(),
        upgrades: vec![upgrade; 6].try_into().unwrap(),
    }
}

#[test]
fn the_largest_consensus_value_fits_a_bristlecone_value() {
    let encoded = xdrs::txs::encode(&largest_consensus_value()).unwrap();
    assert!(
        encoded.len() <= kBristleconeMaxValueBytes as usize,
        "{} bytes",
        encoded.len()
    );
}
