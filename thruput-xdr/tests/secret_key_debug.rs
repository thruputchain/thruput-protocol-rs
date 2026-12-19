//! Debug output of secret keys, alone or inside derived types, never shows
//! the key bytes.

use thruput_xdr::types::{
    Ed25519PublicKey, Ed25519SecretKey, MlDsa65SecretKey, PublicKey, SecretKey,
};
use thruput_xdr::validator::{ValidatorPrivateInfo, ValidatorPublicInfo};

#[test]
fn ed25519_secret_key_debug_is_redacted() {
    assert_eq!(
        format!("{:?}", Ed25519SecretKey::new([0xab; 64])),
        "Ed25519SecretKey(<redacted>)"
    );
}

#[test]
fn mldsa65_secret_key_debug_is_redacted() {
    assert_eq!(
        format!("{:?}", MlDsa65SecretKey::new([0xab; 4032])),
        "MlDsa65SecretKey(<redacted>)"
    );
}

#[test]
fn derived_debug_of_secret_key_is_redacted() {
    let ed25519 = SecretKey::Ed25519 {
        ed25519: Ed25519SecretKey::new([0xab; 64]),
    };
    assert_eq!(
        format!("{ed25519:?}"),
        "Ed25519 { ed25519: Ed25519SecretKey(<redacted>) }"
    );
    let mldsa65 = SecretKey::MlDsa65 {
        mldsa65: Box::new(MlDsa65SecretKey::new([0xab; 4032])),
    };
    assert_eq!(
        format!("{mldsa65:?}"),
        "MlDsa65 { mldsa65: MlDsa65SecretKey(<redacted>) }"
    );
    for key in [&ed25519, &mldsa65] {
        assert!(!format!("{key:#?}").contains("171"));
    }
}

// ValidatorPrivateInfo derives Debug and is the secret a validator's config
// carries, so it is the type most likely to be formatted into a log. Its
// derived impl reaches the key only through the redacted leaf types above.
#[test]
fn derived_debug_of_validator_private_info_is_redacted() {
    let public_info = ValidatorPublicInfo {
        public_key: PublicKey::Ed25519 {
            ed25519: Ed25519PublicKey::new([0x11; 32]),
        },
        address: "127.0.0.1:11625".try_into().unwrap(),
    };
    let ed25519 = ValidatorPrivateInfo {
        public_info: public_info.clone(),
        secret_key: SecretKey::Ed25519 {
            ed25519: Ed25519SecretKey::new([0xab; 64]),
        },
    };
    let mldsa65 = ValidatorPrivateInfo {
        public_info,
        secret_key: SecretKey::MlDsa65 {
            mldsa65: Box::new(MlDsa65SecretKey::new([0xab; 4032])),
        },
    };
    assert!(format!("{ed25519:?}").contains(
        "secret_key: Ed25519 { ed25519: Ed25519SecretKey(<redacted>) }"
    ));
    assert!(format!("{mldsa65:?}").contains(
        "secret_key: MlDsa65 { mldsa65: MlDsa65SecretKey(<redacted>) }"
    ));
    for info in [&ed25519, &mldsa65] {
        assert!(!format!("{info:?}").contains("171"));
        assert!(!format!("{info:#?}").contains("171"));
    }
}
