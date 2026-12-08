use thruput_xdr::program_digests::{PROCEDURES, procedure};
use thruput_xdr::shape_intro::ShapeDigest;

const SCHED_GATEWAY: u32 = 0x7ee7aaaa;

#[test]
fn finds_a_known_procedure() {
    let p = procedure(SCHED_GATEWAY, 1, 6).expect("schedgateway_intro_shapes");
    assert_eq!(p.name, "schedgateway_intro_shapes");
    assert_eq!((p.program, p.version, p.procedure), (SCHED_GATEWAY, 1, 6));
    assert_ne!(p.digest, ShapeDigest::new([0; 32]));
}

#[test]
fn unknown_procedure_is_none() {
    assert!(procedure(SCHED_GATEWAY, 1, 99).is_none());
    assert!(procedure(SCHED_GATEWAY, 2, 6).is_none());
    assert!(procedure(0xdead_beef, 1, 0).is_none());
}

#[test]
fn procedures_are_sorted_and_unique() {
    let keys: Vec<_> = PROCEDURES
        .iter()
        .map(|p| (p.program, p.version, p.procedure))
        .collect();
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn every_procedure_is_found_by_lookup() {
    for p in PROCEDURES {
        assert_eq!(procedure(p.program, p.version, p.procedure), Some(p));
    }
}
