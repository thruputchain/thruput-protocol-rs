//! Checks that the Bristlecone bounds hold what they are sized for.

use crate::{
    kBristleconeMaxKnownValidators, kBristleconeMaxQuorumSetParties,
    kBristleconeMaxSlotEnvelopes,
};

/// The most envelopes Bristlecone's kernel keeps for one correct party at a
/// slot: a proposal, and a vote and an accept in each of SAFE and TIMELY.
const KEPT_ENVELOPES_PER_PARTY: u32 = 5;

/// The slots of which a backfill answer carries all that the kernel keeps: the
/// one asked for, and that of the answering node's latest commit.
const SLOTS_PER_ANSWER: u32 = 2;

// A slot's backfill answer holds what the kernel keeps for every validator at
// these slots, and leaves room for the answering node's own acceptances at
// later ones.
const _: () = assert!(
    SLOTS_PER_ANSWER
        * KEPT_ENVELOPES_PER_PARTY
        * kBristleconeMaxKnownValidators
        < kBristleconeMaxSlotEnvelopes
);

// Discovery carries a snapshot of each party in a quorum set.
const _: () =
    assert!(kBristleconeMaxQuorumSetParties <= kBristleconeMaxKnownValidators);
