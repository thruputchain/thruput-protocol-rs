//! Checks that the Bristlecone bounds hold what they are sized for.

use crate::{
    kBristleconeMaxKnownValidators, kBristleconeMaxQuorumSetParties,
    kBristleconeMaxSlotEnvelopes,
};

/// The most envelopes Bristlecone's kernel keeps for one party at a slot: a
/// proposal, and a vote and an accept in each of SAFE and TIMELY.
const KEPT_ENVELOPES_PER_PARTY: u32 = 5;

// A slot's backfill answer holds what the kernel keeps for every validator.
const _: () = assert!(
    KEPT_ENVELOPES_PER_PARTY * kBristleconeMaxKnownValidators
        <= kBristleconeMaxSlotEnvelopes
);

// Discovery carries a snapshot of each party in a quorum set.
const _: () =
    assert!(kBristleconeMaxQuorumSetParties <= kBristleconeMaxKnownValidators);
