use super::*;

/// The value every implementation of sha256 has to agree on, so a wrong
/// encoding or a swapped byte order cannot pass.
#[test]
fn matches_the_published_digest_of_the_empty_string() {
    assert_eq!(
        sha256_hex(b"").as_str(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc").as_str(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn the_hash_is_always_sixty_four_lowercase_hex_digits() {
    let hash = sha256_hex(b"servo");
    assert_eq!(hash.as_str().len(), 64);
    assert!(
        hash.as_str()
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    );
}
