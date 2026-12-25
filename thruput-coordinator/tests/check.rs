use std::collections::HashMap;
use std::num::NonZeroU64;
use thruput_coordinator::check::{
    BlockRequestLimits, KnownValidators, RequestRefused, SignerRefused,
    SnapshotClaims, SnapshotRefused, dogwood_delivery_message, validator_id,
};
use thruput_coordinator::{
    BristleconeContent, BristleconeEnvelope, BristleconeNote,
    BristleconeProposal, BristleconeQuorumSetSnapshot,
    BristleconeSignedQuorumSetSnapshot,
    BristleconeSignedValidatorInfoSnapshot, BristleconeValidatorInfoSnapshot,
    DogwoodDelivery, DogwoodDeliveryEnvelope, DogwoodRoute, Ed25519PublicKey,
    Ed25519Signature, MissingBlocks, MissingProposal, MissingValues,
    MlDsa65PublicKey, MlDsa65Signature, Signature, SignedMissingBlocks,
    SignedMissingProposal, SignedMissingValues, TimePoint, ValidatorID,
    ValidatorPublicInfo, ValidatorPublicKey, WireBristleconeQuorumSet,
    kRepairMaxValues,
};
use xdrs::Untrusted;

/// A validator's signing key, from `seed`.
struct Validator(ed25519_zebra::SigningKey);

impl Validator {
    fn new(seed: u8) -> Self {
        Self(ed25519_zebra::SigningKey::from([seed; 32]))
    }

    fn key(&self) -> ValidatorPublicKey {
        let bytes: [u8; 32] =
            ed25519_zebra::VerificationKey::from(&self.0).into();
        ValidatorPublicKey::Ed25519 {
            ed25519: Ed25519PublicKey::from(bytes),
        }
    }

    fn id(&self) -> ValidatorID {
        validator_id(&self.key())
    }

    fn info(&self) -> ValidatorPublicInfo {
        ValidatorPublicInfo {
            public_key: self.key(),
            address: Default::default(),
        }
    }

    fn sign_bytes(&self, message: &[u8]) -> Signature {
        Signature::Ed25519 {
            ed25519: Ed25519Signature::from(self.0.sign(message).to_bytes()),
        }
    }

    fn sign<T: xdrs::WriteXDR>(&self, value: &T) -> Signature {
        self.sign_bytes(&xdrs::txs::encode(value).unwrap())
    }
}

/// Validators by their IDs, each with the key it is known by.
#[derive(Default)]
struct Known(HashMap<ValidatorID, ValidatorPublicKey>);

impl Known {
    fn of(validators: &[&Validator]) -> Self {
        Self(validators.iter().map(|v| (v.id(), v.key())).collect())
    }
}

impl KnownValidators for Known {
    fn key(&self, validator: &ValidatorID) -> Option<ValidatorPublicKey> {
        self.0.get(validator).cloned()
    }
}

fn envelope(signer: &Validator, party: ValidatorID) -> BristleconeEnvelope {
    let note = BristleconeNote {
        party,
        slot: 5,
        content: BristleconeContent::BRISTLECONE_PROPOSAL {
            proposal: BristleconeProposal {
                parent_slot: 4,
                value: Default::default(),
            },
        },
    };
    BristleconeEnvelope {
        signature: signer.sign(&note),
        note,
    }
}

fn refusal<T: xdrs::Validate>(value: T, ctx: &T::Context<'_>) -> T::Error {
    Untrusted::new(value).validate(ctx).err().unwrap()
}

/// An envelope passes when its party is known by a key that hashes to it
/// and signed it; otherwise the refusal names what failed.
#[test]
fn an_envelope_is_checked_against_the_validators_the_receiver_knows() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let known = Known::of(&[&v1]);

    assert!(
        Untrusted::new(envelope(&v1, v1.id()))
            .validate(&known)
            .is_ok()
    );
    assert_eq!(
        refusal(envelope(&v2, v2.id()), &known),
        SignerRefused::Unknown { signer: v2.id() }
    );
    assert_eq!(
        refusal(envelope(&v2, v1.id()), &known),
        SignerRefused::BadSignature { signer: v1.id() }
    );
    let misfiled = Known(HashMap::from([(v1.id(), v2.key())]));
    assert_eq!(
        refusal(envelope(&v2, v1.id()), &misfiled),
        SignerRefused::KeyMismatch {
            signer: v1.id(),
            found: v2.id()
        }
    );
}

/// An envelope claims its party and slot, which a receiver can log when it
/// is refused.
#[test]
fn an_envelope_claims_its_party_and_slot() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let forged = Untrusted::new(envelope(&v2, v1.id()));
    assert_eq!(forged.claims(), (v1.id(), 5));
}

/// A request naming a negative height is refused before its signature is
/// checked: this one's signature is not even its caller's.
#[test]
fn a_request_naming_a_negative_height_is_refused_first() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let request = |height: i64, signer: &Validator| {
        let missing_proposal = MissingProposal {
            block_height: thruput_coordinator::BlockHeight::from_blocks(
                height,
            ),
            value_hash: thruput_coordinator::SHA256Hash::from([0; 32]).into(),
        };
        SignedMissingProposal {
            signer: v1.id(),
            signature: signer.sign(&missing_proposal),
            missing_proposal,
        }
    };
    let known = Known::of(&[&v1]);

    assert!(Untrusted::new(request(3, &v1)).validate(&known).is_ok());
    assert_eq!(
        refusal(request(-1, &v2), &known),
        RequestRefused::InvalidHeight
    );
    assert_eq!(
        refusal(request(3, &v2), &known),
        RequestRefused::Caller(SignerRefused::BadSignature {
            signer: v1.id()
        })
    );
    assert_eq!(
        refusal(request(3, &v1), &Known::default()),
        RequestRefused::Caller(SignerRefused::Unknown { signer: v1.id() })
    );
}

/// A request for values asks for at least one and at most as many as a reply
/// holds, checked before its signature.
#[test]
fn a_request_for_values_asks_for_what_a_reply_holds() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let known = Known::of(&[&v1]);
    let request = |height, max_values, signer: &Validator| {
        let missing_values = MissingValues {
            block_height: thruput_coordinator::BlockHeight::from_blocks(
                height,
            ),
            value_hash: thruput_coordinator::SHA256Hash::from([0; 32]).into(),
            max_values,
        };
        SignedMissingValues {
            signer: v1.id(),
            signature: signer.sign(&missing_values),
            missing_values,
        }
    };

    for max_values in [1, kRepairMaxValues] {
        let request = Untrusted::new(request(3, max_values, &v1));
        assert!(request.validate(&known).is_ok(), "{max_values}");
    }
    for max_values in [0, kRepairMaxValues + 1] {
        assert_eq!(
            refusal(request(3, max_values, &v2), &known),
            RequestRefused::ValueCount { max_values }
        );
    }
    assert_eq!(
        refusal(request(-1, 1, &v2), &known),
        RequestRefused::InvalidHeight
    );
    assert_eq!(
        refusal(request(3, 1, &v2), &known),
        RequestRefused::Caller(SignerRefused::BadSignature {
            signer: v1.id()
        })
    );
}

/// A block request from `caller` for `spans`, each `[from, to)`, signed by
/// `signer`.
fn block_request(
    caller: &Validator,
    spans: &[(i64, i64)],
    signer: &Validator,
) -> SignedMissingBlocks {
    let height = thruput_coordinator::BlockHeight::from_blocks;
    let missing_blocks = MissingBlocks {
        spans: xdrs::VecM(
            spans
                .iter()
                .map(|&(from, to)| thruput_coordinator::CatchupSpan {
                    from_block_height: height(from),
                    to_block_height: height(to),
                })
                .collect(),
        ),
    };
    SignedMissingBlocks {
        signer: caller.id(),
        signature: signer.sign(&missing_blocks),
        missing_blocks,
    }
}

/// A block request's spans must be non-empty and ascending with a gap
/// between each and the next, so that it names each height once. That is
/// checked before its signature: this one's signature is not its caller's.
#[test]
fn a_block_request_must_name_its_spans_canonically() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let known = Known::of(&[&v1]);
    let limits = BlockRequestLimits {
        known: &known,
        max_heights: NonZeroU64::MAX,
    };

    for spans in [&[][..], &[(1, 3)], &[(1, 3), (5, 8)]] {
        let request = block_request(&v1, spans, &v1);
        assert!(
            Untrusted::new(request).validate(&limits).is_ok(),
            "{spans:?}"
        );
    }
    let repeated = [(1, 3), (1, 3)];
    let overlapping = [(1, 4), (3, 6)];
    let touching = [(1, 3), (3, 5)];
    let descending = [(5, 8), (1, 3)];
    for spans in [
        &[(3, 3)][..],
        &[(5, 3)],
        &repeated,
        &overlapping,
        &touching,
        &descending,
    ] {
        assert_eq!(
            refusal(block_request(&v1, spans, &v2), &limits),
            RequestRefused::NonCanonicalSpans,
            "{spans:?}"
        );
    }
}

/// A block request may cover at most the receiver's limit of heights across
/// its spans, checked before its signature.
#[test]
fn a_block_request_covers_at_most_the_receivers_limit() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let known = Known::of(&[&v1]);
    let limits = BlockRequestLimits {
        known: &known,
        max_heights: NonZeroU64::new(10).unwrap(),
    };

    let at_the_limit = [(0, 4), (5, 11)];
    assert!(
        Untrusted::new(block_request(&v1, &at_the_limit, &v1))
            .validate(&limits)
            .is_ok()
    );
    for spans in [&[(0, 4), (5, 12)][..], &[(0, i64::MAX)]] {
        assert_eq!(
            refusal(block_request(&v1, spans, &v2), &limits),
            RequestRefused::TooManyHeights,
            "{spans:?}"
        );
    }
}

/// The all-zero delivery, the shortest the encoding admits.
fn zero_delivery() -> DogwoodDelivery {
    (0..4096)
        .find_map(|len| xdrs::txs::decode(&vec![0; len]).ok())
        .unwrap()
}

/// The message is the bytes chuckd signs: `cxs(DomainSeparator(
/// "DogwoodDelivery"))`, an `ext` of 0, the name's length and the name, then
/// the BLAKE3 digest of the delivery's XDR encoding.
#[test]
fn a_delivery_message_is_the_separator_and_the_digest() {
    let delivery = zero_delivery();
    let digest = blake3::hash(&xdrs::txs::encode(&delivery).unwrap());
    let expected =
        [&b"\x00\x0fDogwoodDelivery"[..], digest.as_bytes()].concat();
    assert_eq!(dogwood_delivery_message(&delivery), expected);
    assert_eq!(expected.len(), 49);
}

/// A delivery's signature is over its message, not its XDR encoding.
#[test]
fn a_delivery_is_signed_over_its_message() {
    let v1 = Validator::new(1);
    let mut delivery = zero_delivery();
    delivery.source_id = v1.id();
    let known = Known::of(&[&v1]);

    let signed = DogwoodDeliveryEnvelope {
        signature: v1.sign_bytes(&dogwood_delivery_message(&delivery)),
        delivery: delivery.clone(),
    };
    assert!(Untrusted::new(signed).validate(&known).is_ok());
    let over_xdr = DogwoodDeliveryEnvelope {
        signature: v1.sign(&delivery),
        delivery,
    };
    assert_eq!(
        refusal(over_xdr, &known),
        SignerRefused::BadSignature { signer: v1.id() }
    );
}

/// A key A of order 8.
const ORDER_8: [u8; 32] = [
    0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76,
    0x0d, 0x10, 0x67, 0x0f, 0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6,
    0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac, 0x03, 0x7a,
];

/// The signature with the identity as its commitment R, and s = 0.
fn identity_signature() -> Signature {
    let mut signature = [0; 64];
    signature[0] = 1;
    Signature::Ed25519 {
        ed25519: Ed25519Signature::from(signature),
    }
}

/// An envelope naming the validator whose key is `key`, with `signature`,
/// and a receiver that knows that validator by `key`.
fn signed_as(
    key: &ValidatorPublicKey,
    slot: i64,
    signature: Signature,
) -> (BristleconeEnvelope, Known) {
    let mut signed = envelope(&Validator::new(1), validator_id(key));
    signed.note.slot = slot;
    signed.signature = signature;
    let known = Known(HashMap::from([(validator_id(key), key.clone())]));
    (signed, known)
}

/// Signatures verify by ZIP-215, as hogd verifies them. Under its cofactored
/// equation [8](sB - R - kA) = 0, a key of order 8 signs every message with
/// the identity as R and s = 0, as 8 kills the key's torsion; RFC 8032's
/// cofactorless sB = R + kA holds only when 8 divides the challenge k.
#[test]
fn signatures_verify_by_zip215() {
    let key = ValidatorPublicKey::Ed25519 {
        ed25519: Ed25519PublicKey::from(ORDER_8),
    };
    for slot in [0, 1, 42, i64::MAX] {
        let (signed, known) = signed_as(&key, slot, identity_signature());
        assert!(
            Untrusted::new(signed).validate(&known).is_ok(),
            "slot {slot}"
        );
    }
}

/// A key that is not a point on the curve verifies nothing, not even the
/// signature that a key of order 8 verifies for every message.
#[test]
fn a_key_off_the_curve_verifies_nothing() {
    // y = 2 is not the y-coordinate of a point on the curve.
    let mut not_a_point = [0; 32];
    not_a_point[0] = 2;
    let key = ValidatorPublicKey::Ed25519 {
        ed25519: Ed25519PublicKey::from(not_a_point),
    };
    let (signed, known) = signed_as(&key, 5, identity_signature());
    assert_eq!(
        refusal(signed, &known),
        SignerRefused::BadSignature {
            signer: validator_id(&key)
        }
    );
}

/// Only Ed25519 verifies: neither a key nor a signature in another scheme.
#[test]
fn only_ed25519_verifies() {
    let ml_dsa_key = ValidatorPublicKey::MlDsa65 {
        mldsa65: Box::new(MlDsa65PublicKey::from([0; 1952])),
    };
    let ml_dsa_signature = Signature::MlDsa65 {
        mldsa65: Box::new(MlDsa65Signature::from([0; 3309])),
    };
    let (signed, known) = signed_as(&ml_dsa_key, 5, ml_dsa_signature.clone());
    assert_eq!(
        refusal(signed, &known),
        SignerRefused::BadSignature {
            signer: validator_id(&ml_dsa_key)
        }
    );

    let v1 = Validator::new(1);
    let mut signed = envelope(&v1, v1.id());
    signed.signature = ml_dsa_signature;
    assert_eq!(
        refusal(signed, &Known::of(&[&v1])),
        SignerRefused::BadSignature { signer: v1.id() }
    );
}

/// Every field of a delivery is signed: a change to any one, or to the
/// signature, fails the check.
#[test]
fn every_field_of_a_delivery_is_signed() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let known = Known::of(&[&v1, &v2]);
    let mut delivery = zero_delivery();
    delivery.source_id = v1.id();
    delivery.pkg.chunk.chunk = b"abc".to_vec().try_into().unwrap();
    let signed = DogwoodDeliveryEnvelope {
        signature: v1.sign_bytes(&dogwood_delivery_message(&delivery)),
        delivery,
    };
    assert!(Untrusted::new(signed.clone()).validate(&known).is_ok());

    type Tamper = (&'static str, fn(&mut DogwoodDelivery));
    let tampers: [Tamper; 13] = [
        ("source id", |d| d.source_id = Validator::new(2).id()),
        ("route hash", |d| {
            d.route = DogwoodRoute::DogwoodTransmissionPayload {
                route_hash: [0xbb; 32].into(),
            };
        }),
        ("route kind", |d| {
            d.route = DogwoodRoute::DogwoodTransmissionRoute {
                route_tree: Default::default(),
            };
        }),
        ("transmission id", |d| {
            d.pkg.transmission.transmission_id += 1
        }),
        ("payload bytes", |d| {
            d.pkg.transmission.num_payload_bytes += 1
        }),
        ("payload sheaves", |d| {
            d.pkg.transmission.num_payload_sheaves += 1
        }),
        ("parity sheaves", |d| {
            d.pkg.transmission.num_parity_sheaves += 1
        }),
        ("bytes per chunk", |d| {
            d.pkg.transmission.max_bytes_per_chunk += 1
        }),
        ("shuffle seed", |d| d.pkg.transmission.shuffle_seed += 1),
        ("sheaf index", |d| d.pkg.chunk.sheaf_index += 1),
        ("chunk index", |d| d.pkg.chunk.chunk_index += 1),
        ("chunk byte", |d| {
            d.pkg.chunk.chunk = b"abd".to_vec().try_into().unwrap();
        }),
        ("chunk length", |d| {
            d.pkg.chunk.chunk = b"ab".to_vec().try_into().unwrap();
        }),
    ];
    for (name, tamper) in tampers {
        let mut tampered = signed.clone();
        tamper(&mut tampered.delivery);
        let signer = tampered.delivery.source_id;
        assert_eq!(
            refusal(tampered, &known),
            SignerRefused::BadSignature { signer },
            "{name}"
        );
    }

    let mut flipped = signed;
    let Signature::Ed25519 { ed25519 } = &mut flipped.signature else {
        unreachable!()
    };
    let mut bytes: [u8; 64] = **ed25519;
    bytes[0] ^= 1;
    *ed25519 = Ed25519Signature::from(bytes);
    assert_eq!(
        refusal(flipped, &known),
        SignerRefused::BadSignature { signer: v1.id() }
    );
}

fn qset_snapshot(
    signer: &Validator,
    at: u64,
) -> BristleconeSignedQuorumSetSnapshot {
    let quorum_set_snapshot = BristleconeQuorumSetSnapshot {
        timestamp: TimePoint::from_unix_nanos(at),
        quorum_set: WireBristleconeQuorumSet {
            nodes: Default::default(),
            parties: Default::default(),
        },
    };
    BristleconeSignedQuorumSetSnapshot {
        signer: signer.info(),
        signature: signer.sign(&quorum_set_snapshot),
        quorum_set_snapshot,
    }
}

fn info_snapshot(
    signer: &Validator,
    of: &Validator,
    at: u64,
) -> BristleconeSignedValidatorInfoSnapshot {
    let validator_snapshot = BristleconeValidatorInfoSnapshot {
        timestamp: TimePoint::from_unix_nanos(at),
        validator: of.info(),
    };
    BristleconeSignedValidatorInfoSnapshot {
        signer: signer.info(),
        signature: signer.sign(&validator_snapshot),
        validator_snapshot,
    }
}

/// A quorum-set snapshot passes when its signer signed it.
#[test]
fn a_quorum_set_snapshot_must_be_signed_by_its_signer() {
    let v1 = Validator::new(1);
    assert!(Untrusted::new(qset_snapshot(&v1, 2)).validate(&()).is_ok());
    let mut forged = qset_snapshot(&v1, 2);
    forged.quorum_set_snapshot.timestamp = TimePoint::from_unix_nanos(3);
    assert_eq!(
        refusal(forged, &()),
        SnapshotRefused::BadSignature { signer: v1.id() }
    );
}

/// Validator info passes only when the validator it describes signed it.
#[test]
fn validator_info_must_be_signed_by_the_validator_it_describes() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    assert!(
        Untrusted::new(info_snapshot(&v1, &v1, 1))
            .validate(&())
            .is_ok()
    );
    assert_eq!(
        refusal(info_snapshot(&v2, &v1, 1), &()),
        SnapshotRefused::NotSelfSigned {
            signer: v2.id(),
            validator: v1.id()
        }
    );
    let mut forged = info_snapshot(&v2, &v1, 1);
    forged.signer = v1.info();
    assert_eq!(
        refusal(forged, &()),
        SnapshotRefused::BadSignature { signer: v1.id() }
    );
}

/// A snapshot claims its signer and timestamp before its check, a forged
/// one's too; validator info signed by another claims that signer, not the
/// validator it describes.
#[test]
fn a_snapshot_claims_its_signer_and_timestamp() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let mut forged = qset_snapshot(&v1, 7);
    forged.quorum_set_snapshot.timestamp = TimePoint::from_unix_nanos(8);
    assert_eq!(
        Untrusted::new(forged).claims(),
        SnapshotClaims {
            signer: v1.id(),
            timestamp: TimePoint::from_unix_nanos(8)
        }
    );
    assert_eq!(
        Untrusted::new(info_snapshot(&v2, &v1, 7)).claims(),
        SnapshotClaims {
            signer: v2.id(),
            timestamp: TimePoint::from_unix_nanos(7)
        }
    );
}
