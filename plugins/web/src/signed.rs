//! What a browser signs, and whether it did.

use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

/// What is signed, and for whom, so that a signature is good for nothing else.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Signed<'a> {
    /// The ID of this Servo.
    pub(crate) servo: &'a str,
    /// The address of the page, with its scheme and port.
    pub(crate) address: &'a str,
    pub(crate) challenge: &'a [u8],
    pub(crate) does: Does<'a>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Does<'a> {
    SignIn { code: &'a str, key: &'a [u8] },
    Connect,
}

impl Signed<'_> {
    /// Each part has its length before it, so no two can be read as one another. The page
    /// makes the same bytes in `app/page/src/host/key.ts`.
    fn bytes(&self) -> Vec<u8> {
        let head = |does: &'static str| {
            vec![
                &b"servo web 1"[..],
                does.as_bytes(),
                self.servo.as_bytes(),
                self.address.as_bytes(),
                self.challenge,
            ]
        };
        let parts = match self.does {
            Does::Connect => head("connect"),
            Does::SignIn { code, key } => {
                let mut parts = head("sign-in");
                parts.extend([code.as_bytes(), key]);
                parts
            }
        };
        let mut bytes = Vec::new();
        for part in parts {
            bytes.extend((part.len() as u64).to_be_bytes());
            bytes.extend(part);
        }
        bytes
    }

    /// Whether `signature` is that of whoever has the private half of `key`, a point of P-256
    /// that is written whole.
    pub(crate) fn is_by(&self, key: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key)
            .verify(&self.bytes(), signature)
            .is_ok()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

    use super::*;

    /// The key of a browser.
    pub(crate) struct Key(EcdsaKeyPair);

    impl Key {
        pub(crate) fn new() -> Self {
            let (random, rule) = (SystemRandom::new(), &ECDSA_P256_SHA256_FIXED_SIGNING);
            let pair = EcdsaKeyPair::generate_pkcs8(rule, &random).expect("a key");
            Self(EcdsaKeyPair::from_pkcs8(rule, pair.as_ref(), &random).expect("its own form"))
        }

        pub(crate) fn public(&self) -> &[u8] {
            self.0.public_key().as_ref()
        }

        pub(crate) fn sign(&self, signed: &Signed<'_>) -> Vec<u8> {
            let made = self.0.sign(&SystemRandom::new(), &signed.bytes());
            made.expect("a signature").as_ref().to_vec()
        }
    }

    const CONNECT: Signed<'_> = Signed {
        servo: "s",
        address: "http://localhost:5470",
        challenge: &[1; 32],
        does: Does::Connect,
    };

    #[test]
    fn a_signature_is_good_for_what_was_signed_and_nothing_else() {
        let (key, other) = (Key::new(), Key::new());
        let signature = key.sign(&CONNECT);
        assert!(CONNECT.is_by(key.public(), &signature));
        assert!(!CONNECT.is_by(other.public(), &signature));
        assert!(!CONNECT.is_by(&[], &signature));
        assert!(!CONNECT.is_by(key.public(), &[]));
        let (code, public) = ("7K3M", key.public());
        for changed in [
            Signed {
                servo: "t",
                ..CONNECT
            },
            Signed {
                address: "http://localhost:5471",
                ..CONNECT
            },
            Signed {
                address: "https://localhost:5470",
                ..CONNECT
            },
            Signed {
                challenge: &[2; 32],
                ..CONNECT
            },
            Signed {
                does: Does::SignIn { code, key: public },
                ..CONNECT
            },
        ] {
            assert!(!changed.is_by(public, &signature), "{changed:?}");
        }
    }

    #[test]
    fn what_stands_in_one_part_cannot_move_to_the_next() {
        let one = Signed {
            servo: "ab",
            address: "c",
            ..CONNECT
        };
        let other = Signed {
            servo: "a",
            address: "bc",
            ..CONNECT
        };
        assert_ne!(one.bytes(), other.bytes());
    }

    /// Made by WebCrypto, as the page does (`app/page/test/key.test.ts` has the same).
    #[test]
    fn the_page_signs_the_same_bytes() {
        let signed = Signed {
            servo: "0123456789abcdef",
            address: "http://localhost:5470",
            challenge: &[7; 32],
            does: Does::SignIn {
                code: "7K3M-Q9TX-4HBC",
                key: &[4; 65],
            },
        };
        let hash = ring::digest::digest(&ring::digest::SHA256, &signed.bytes());
        assert_eq!(
            crate::base64::encode(hash.as_ref()),
            "BQNcv6BCKbMzH0ibeNjiEkyLMzvzsCpDA1aDsUlKwos"
        );
    }
}
