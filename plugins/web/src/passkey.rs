//! A passkey: a second step that a browser has its owner do, such as with a fingerprint, when it
//! was away. What the browser writes about it is that of `WebAuthn`
//! (<https://www.w3.org/TR/webauthn-3/>).
//!
//! No attestation is asked for and none is read, so a passkey that is new is taken as the page
//! hands it over. The page is that of a browser that is in.

use ring::digest::{SHA256, digest};
use ring::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use serde::{Deserialize, Serialize};

use crate::base64;

/// What stands before the point in a public key of P-256, as a browser writes one (RFC 5480).
const P256: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
/// A point that is written whole.
const POINT: usize = 65;
/// Where the flags stand, after the hash of the name.
const FLAGS: usize = 32;
/// Somebody touched it, it knew them, and a new passkey follows.
const PRESENT: u8 = 0x01;
const VERIFIED: u8 = 0x04;
const HOLDS_NEW: u8 = 0x40;
/// Where the length of the ID of a new one stands, after a counter and the kind of its keeper.
const ID_LENGTH: usize = 32 + 1 + 4 + 16;

/// A passkey that a browser is asked for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passkey {
    /// What the browser finds it by.
    pub id: String,
    /// The public half, a point of P-256.
    key: String,
}

/// What a page hands over of a passkey that was made for it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Made {
    id: String,
    /// The public half, as `getPublicKey` writes it.
    key: String,
    client: String,
    data: String,
}

/// What a page hands over when the owner used one.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Used {
    client: String,
    data: String,
    signature: String,
}

/// What the browser itself says of the page that asked. A page cannot change it, and there can be
/// more in it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Client {
    r#type: String,
    challenge: String,
    origin: String,
    #[serde(default)]
    cross_origin: bool,
}

/// Which page asked, and for what.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Asker<'a> {
    /// The address of the page, with its scheme and port.
    pub(crate) address: &'a str,
    pub(crate) challenge: &'a [u8],
}

impl Asker<'_> {
    /// Whether the browser says in `client` that this page asked. Every port of `localhost` can
    /// ask for the same passkeys, and only this tells them apart.
    fn is_in(&self, client: &[u8], r#type: &str) -> bool {
        serde_json::from_slice::<Client>(client).is_ok_and(|it| {
            it.r#type == r#type
                && it.challenge == base64::encode(self.challenge)
                && it.origin == self.address
                && !it.cross_origin
        })
    }

    /// Whether `data` is for the name of this page, and its keeper knew the owner.
    fn knows_owner(&self, data: &[u8]) -> bool {
        let known = PRESENT | VERIFIED;
        data.get(..FLAGS) == Some(digest(&SHA256, self.name().as_bytes()).as_ref())
            && data.get(FLAGS).is_some_and(|it| it & known == known)
    }

    /// The address without its scheme and port, which is what a passkey belongs to.
    fn name(&self) -> &str {
        let host = self
            .address
            .split_once("://")
            .map_or(self.address, |it| it.1);
        host.rsplit_once(':').map_or(host, |it| it.0)
    }
}

impl Made {
    /// The passkey, or nothing when it was not made for `asker` or is not one that is known here.
    pub(crate) fn by(self, asker: Asker<'_>) -> Option<Passkey> {
        let client = base64::decode(&self.client)?;
        let data = base64::decode(&self.data)?;
        let key = base64::decode(&self.key)?;
        let point = key.strip_prefix(&P256)?;
        let (length, rest) = data.get(ID_LENGTH..)?.split_at_checked(2)?;
        let length = usize::from(u16::from_be_bytes(length.try_into().ok()?));
        let is_good = asker.is_in(&client, "webauthn.create")
            && asker.knows_owner(&data)
            && data.get(FLAGS)? & HOLDS_NEW != 0
            && length > 0
            && rest.get(..length)? == base64::decode(&self.id)?
            && point.len() == POINT
            && point.first() == Some(&4);
        is_good.then(|| Passkey {
            id: self.id,
            key: base64::encode(point),
        })
    }
}

impl Passkey {
    /// Whether the owner used this one just now, for `asker`.
    ///
    /// The counter in there is not read: one that is on several devices always has zero.
    pub(crate) fn is_used(&self, used: &Used, asker: Asker<'_>) -> bool {
        let parts =
            [&self.key, &used.client, &used.data, &used.signature].map(|it| base64::decode(it));
        let [Some(key), Some(client), Some(mut data), Some(signature)] = parts else {
            return false;
        };
        if !asker.is_in(&client, "webauthn.get") || !asker.knows_owner(&data) {
            return false;
        }
        data.extend(digest(&SHA256, &client).as_ref());
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key)
            .verify(&data, &signature)
            .is_ok()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
    use serde_json::{Value, json};

    use super::*;

    const HERE: Asker<'_> = Asker {
        address: "http://localhost:5470",
        challenge: &[1; 32],
    };

    /// What keeps a passkey, such as the keychain.
    pub(crate) struct Keeper {
        pair: EcdsaKeyPair,
        pub(crate) name: &'static str,
        pub(crate) flags: u8,
    }

    impl Keeper {
        pub(crate) fn new() -> Self {
            let (random, rule) = (SystemRandom::new(), &ECDSA_P256_SHA256_ASN1_SIGNING);
            let pair = EcdsaKeyPair::generate_pkcs8(rule, &random).expect("a key");
            Self {
                pair: EcdsaKeyPair::from_pkcs8(rule, pair.as_ref(), &random).expect("its own form"),
                name: "localhost",
                flags: PRESENT | VERIFIED,
            }
        }

        fn client(r#type: &str, asker: Asker<'_>) -> Vec<u8> {
            json!({
                "type": r#type, "challenge": base64::encode(asker.challenge),
                "origin": asker.address, "crossOrigin": false, "more": "to come",
            })
            .to_string()
            .into_bytes()
        }

        fn data(&self, more: u8) -> Vec<u8> {
            let mut data = digest(&SHA256, self.name.as_bytes()).as_ref().to_vec();
            data.push(self.flags | more);
            data.extend([0; 4]);
            data
        }

        pub(crate) fn makes(&self, asker: Asker<'_>) -> Value {
            let mut data = self.data(HOLDS_NEW);
            data.extend([0; 16]);
            data.extend([0, 3]);
            data.extend(b"one, and its key once more");
            json!({
                "id": base64::encode(b"one"),
                "key": base64::encode(&[&P256[..], self.pair.public_key().as_ref()].concat()),
                "client": base64::encode(&Self::client("webauthn.create", asker)),
                "data": base64::encode(&data),
            })
        }

        pub(crate) fn uses(&self, asker: Asker<'_>) -> Value {
            let (client, data) = (Self::client("webauthn.get", asker), self.data(0));
            let signed = [&data[..], digest(&SHA256, &client).as_ref()].concat();
            let signature = self.pair.sign(&SystemRandom::new(), &signed);
            json!({
                "client": base64::encode(&client), "data": base64::encode(&data),
                "signature": base64::encode(signature.expect("a signature").as_ref()),
            })
        }
    }

    fn made(said: Value) -> Option<Passkey> {
        serde_json::from_value::<Made>(said).ok()?.by(HERE)
    }

    fn is_used(passkey: &Passkey, said: Value) -> bool {
        let used = serde_json::from_value(said).expect("its own form");
        passkey.is_used(&used, HERE)
    }

    const ELSEWHERE: [Asker<'_>; 3] = [
        Asker {
            address: "http://localhost:3000",
            ..HERE
        },
        Asker {
            address: "https://localhost:5470",
            ..HERE
        },
        Asker {
            challenge: &[2; 32],
            ..HERE
        },
    ];

    #[test]
    fn one_that_was_made_here_opens_here() {
        let keeper = Keeper::new();
        let passkey = made(keeper.makes(HERE)).expect("a good one");
        assert_eq!(passkey.id, base64::encode(b"one"));
        assert!(is_used(&passkey, keeper.uses(HERE)));
        assert!(!is_used(&passkey, Keeper::new().uses(HERE)));
        for asker in ELSEWHERE {
            assert!(!is_used(&passkey, keeper.uses(asker)), "{asker:?}");
            assert_eq!(made(keeper.makes(asker)), None, "{asker:?}");
        }
    }

    #[test]
    fn its_keeper_has_to_know_the_owner_and_the_name() {
        let good = Keeper::new();
        let passkey = made(good.makes(HERE)).expect("a good one");
        for (name, flags) in [
            ("localhost", PRESENT),
            ("localhost", VERIFIED),
            ("example.com", PRESENT | VERIFIED),
        ] {
            let keeper = Keeper {
                name,
                flags,
                ..Keeper::new()
            };
            assert_eq!(made(keeper.makes(HERE)), None, "{name} {flags}");
            let same = Keeper {
                pair: Keeper::new().pair,
                ..keeper
            };
            assert!(!is_used(&passkey, same.uses(HERE)));
        }
        let mut weak = good;
        weak.flags = PRESENT;
        assert!(!is_used(&passkey, weak.uses(HERE)));
    }

    #[test]
    fn what_is_put_together_from_two_is_none() {
        let keeper = Keeper::new();
        let passkey = made(keeper.makes(HERE)).expect("a good one");
        let (used, made_one) = (keeper.uses(HERE), keeper.makes(HERE));
        for part in ["client", "data"] {
            let mut said = used.clone();
            said[part] = made_one[part].clone();
            assert!(!is_used(&passkey, said), "{part}");
        }
        for (part, other) in [
            ("client", used["client"].clone()),
            ("data", used["data"].clone()),
            ("id", json!(base64::encode(b"two"))),
            ("id", json!("=")),
            ("key", json!(base64::encode(&[4; POINT]))),
            ("key", json!(base64::encode(&[&P256[..], &[4; 9]].concat()))),
            ("more", json!(1)),
        ] {
            let mut said = made_one.clone();
            said[part] = other;
            assert_eq!(made(said), None, "{part}");
        }
    }
}
