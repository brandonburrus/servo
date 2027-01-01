//! Holds an encoder's frozen versions to the bytes recorded for them.

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Deserialize;
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{BlobRef, Media, ModelRequest};

use super::{EncodeAt, EncodeError};

#[derive(Deserialize)]
struct Corpus {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    #[serde(default = "test_model")]
    model: String,
    #[serde(default)]
    extra_body: Map<String, Value>,
    request: ModelRequest,
    #[serde(default)]
    media: Vec<MediaFixture>,
    expected: BTreeMap<u32, Expected>,
}

fn test_model() -> String {
    "test-model".to_owned()
}

#[derive(Deserialize)]
struct MediaFixture {
    blob: BlobRef,
    base64: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Expected {
    Body { body: String },
    Error { error: String },
}

/// Every historical version the build promises to replay stays frozen to the
/// bytes and refusals recorded in `corpus`. Editing an old encoder fails this;
/// changing today's encoding means adding a version and a new expected map.
pub(super) fn assert_frozen(corpus: &str, supported: &[u32], encode_body_at: EncodeAt) {
    let corpus: Corpus = serde_json::from_str(corpus).expect("corpus parses");
    for case in corpus.cases {
        assert_eq!(
            case.expected.keys().copied().collect::<Vec<_>>(),
            supported,
            "{}: every supported version has a recorded outcome",
            case.name
        );
        let mut media = Media::default();
        for item in &case.media {
            let bytes = BASE64.decode(&item.base64).expect("base64");
            media.insert(item.blob.clone(), bytes);
        }
        let mut request = case.request;
        request.media = media;
        for &version in supported {
            let outcome = match encode_body_at(version, &case.model, &case.extra_body, &request) {
                Ok(wire) => Ok(String::from_utf8(wire.body).expect("utf8")),
                Err(EncodeError::Encode(error)) => Err(error.to_string()),
                Err(EncodeError::UnsupportedVersion(other)) => {
                    panic!("{}: version {version} refused as {other}", case.name)
                }
            };
            match (&case.expected[&version], outcome) {
                (Expected::Body { body }, Ok(actual)) => assert_eq!(
                    &actual, body,
                    "{}: version {version} bytes changed",
                    case.name
                ),
                (Expected::Error { error }, Err(actual)) => assert_eq!(
                    &actual, error,
                    "{}: version {version} refusal changed",
                    case.name
                ),
                _ => panic!("{}: version {version} outcome changed", case.name),
            }
        }
    }
}
