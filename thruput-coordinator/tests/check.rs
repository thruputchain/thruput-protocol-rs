use std::collections::HashMap;
use thruput_coordinator::check::{
    EnvelopeClaims, KnownValidators, RequestRefused, SignerRefused,
    SnapshotClaims, SnapshotRefused, dogwood_delivery_message, note_hash,
    validator_id,
};
use thruput_coordinator::{
    BristleconeContent, BristleconeEnvelope, BristleconeNote,
    BristleconeProposal, BristleconeQuorumSetSnapshot,
    BristleconeSignedQuorumSetSnapshot,
    BristleconeSignedValidatorInfoSnapshot, BristleconeValidatorInfoSnapshot,
    DogwoodDelivery, DogwoodDeliveryEnvelope, Ed25519PublicKey,
    Ed25519Signature, MissingProposal, Signature, SignedMissingProposal,
    TimePoint, ValidatorID, ValidatorPublicInfo, ValidatorPublicKey,
    WireBristleconeQuorumSet,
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
/// is refused, and the hash of its note, which another signature does not
/// change.
#[test]
fn an_envelope_claims_its_party_slot_and_note() {
    let (v1, v2) = (Validator::new(1), Validator::new(2));
    let signed = envelope(&v1, v1.id());
    let forged = envelope(&v2, v1.id());
    let claims = EnvelopeClaims {
        party: v1.id(),
        slot: 5,
        note_hash: note_hash(&signed.note),
    };
    assert_ne!(signed, forged);
    assert_eq!(Untrusted::new(signed).claims(), claims);
    assert_eq!(Untrusted::new(forged).claims(), claims);

    let another = Untrusted::new(envelope(&v2, v2.id()));
    assert_ne!(another.claims().note_hash, claims.note_hash);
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
