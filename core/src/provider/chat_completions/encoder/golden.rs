use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Deserialize;
use serde_json::Map;
use servo_agent_sdk::{BlobRef, Media, ModelRequest};

use super::{EncodeError, SUPPORTED_ENCODER_VERSIONS, encode_body_at};

const CORPUS: &str = include_str!("../../../../tests/fixtures/encoders/corpus.json");

#[derive(Deserialize)]
struct Corpus {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    request: ModelRequest,
    #[serde(default)]
    media: Vec<MediaFixture>,
    expected: BTreeMap<u32, Expected>,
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
/// bytes and refusals recorded here. Editing an old encoder fails this test;
/// changing today's encoding means adding a version and a new expected map.
#[test]
fn frozen_encoders_match_the_golden_corpus() {
    let corpus: Corpus = serde_json::from_str(CORPUS).expect("corpus parses");
    for case in corpus.cases {
        assert_eq!(
            case.expected.keys().copied().collect::<Vec<_>>(),
            SUPPORTED_ENCODER_VERSIONS,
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
        for &version in SUPPORTED_ENCODER_VERSIONS {
            let outcome = match encode_body_at(version, "test-model", &Map::new(), &request) {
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

#[test]
fn an_unknown_encoder_version_is_unsupported() {
    let request = ModelRequest::new(
        String::new(),
        Vec::new(),
        Vec::new(),
        Map::new(),
        None,
        false,
        Media::default(),
    );
    let unknown = super::ENCODER_VERSION + 1;
    assert!(matches!(
        encode_body_at(unknown, "m", &Map::new(), &request),
        Err(EncodeError::UnsupportedVersion(version)) if version == unknown
    ));
}
