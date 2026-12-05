use super::{fingerprint, redact, redact_bytes};

#[test]
fn redaction_hides_values_but_keeps_correlation() {
    let value = "secret-account-id";
    let first = redact(value);
    let second = redact(value);
    assert_eq!(first, second, "redaction must be stable within a log");
    assert!(first.contains("redacted(len=17,fp="), "{first}");
    assert!(!first.contains(value), "{first}");
    assert_ne!(redact("another-account"), first);
    assert_eq!(redact(""), "none");
    assert_eq!(fingerprint("abc").len(), 16);
}

#[test]
fn byte_redaction_hides_session_and_key_material() {
    let session = b"0123456789abcdef0123456789abcdef";
    let line = redact_bytes(session);
    assert!(line.contains("redacted(len=32,fp="), "{line}");
    assert!(!line.contains("0123456789abcdef"), "{line}");
    assert_eq!(redact_bytes(&[]), "none");
}
