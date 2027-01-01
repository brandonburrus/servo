use serde_json::Map;
use servo_agent_plugin_sdk::{Media, ModelRequest};

use super::{EncodeError, SUPPORTED_ENCODER_VERSIONS, encode_body_at};
use crate::provider::golden::assert_frozen;

#[test]
fn frozen_encoders_match_the_golden_corpus() {
    assert_frozen(
        include_str!("../../../../tests/fixtures/encoders/corpus.json"),
        SUPPORTED_ENCODER_VERSIONS,
        encode_body_at,
    );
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
    // Versions 1, 2, and 5 were in no release, so no log names them.
    for unknown in [1, 2, 5, super::ENCODER_VERSION + 1] {
        assert!(matches!(
            encode_body_at(unknown, "m", &Map::new(), &request),
            Err(EncodeError::UnsupportedVersion(version)) if version == unknown
        ));
    }
}
