//! Random secrets, and the hashes kept in their place.

use ring::digest::{SHA256, digest};

pub type Hash = [u8; 32];

/// Characters in a secret or a PKCE challenge: 32 bytes in base64url.
pub const LENGTH: usize = 43;

/// 256 random bits, safe to put in an address.
pub fn secret() -> String {
    base64url(&random::<32>())
}

/// Identifies something in the API without giving anything away about it.
pub fn public_id() -> String {
    base64url(&random::<16>())
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    // Without randomness nothing here is safe, and Linux always has it.
    getrandom::fill(&mut bytes).expect("the system has no random numbers");
    bytes
}

pub fn hash(secret: &str) -> Hash {
    let mut hash = [0; 32];
    hash.copy_from_slice(digest(&SHA256, secret.as_bytes()).as_ref());
    hash
}

/// Names a file by its content.
pub fn fingerprint(content: &[u8]) -> String {
    base64url(digest(&SHA256, content).as_ref())
}

/// The PKCE S256 challenge that belongs to a verifier.
pub fn challenge(verifier: &str) -> String {
    base64url(&hash(verifier))
}

/// Whether `text` looks like a secret or a challenge.
pub fn is_well_formed(text: &str) -> bool {
    text.len() == LENGTH && is_url_safe(text)
}

pub fn is_url_safe(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn base64url(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let bits = group
            .iter()
            .chain([0, 0].iter())
            .take(3)
            .fold(0, |bits, byte| bits << 8 | usize::from(*byte));
        for digit in 0..=group.len() {
            text.push(char::from(DIGITS[bits >> (18 - 6 * digit) & 63]));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenges_follow_the_pkce_standard() {
        // The example in RFC 7636, appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(&[0xfb, 0xff, 0xfe]), "-__-");
    }

    #[test]
    fn secrets_are_long_and_differ() {
        assert!(is_well_formed(&secret()));
        assert_ne!(secret(), secret());
        assert_eq!(public_id().len(), 22);
        assert!(!is_well_formed(&"a".repeat(42)));
        assert!(!is_well_formed(&format!("{}&", "a".repeat(42))));
    }
}
