use super::Reply;

#[test]
fn a_reply_reads_every_field_the_endpoint_can_be_scripted_with() {
    let reply: Reply = serde_saphyr::from_str(
        r#"
status: 429
error_body: { error: { code: insufficient_quota } }
headers: { retry-after-ms: "1500" }
refusal: no
finish_reason: content_filter
served: { model: other, system_fingerprint: fp, service_tier: flex }
disconnect: true
assert: { min_gap_ms: 100 }
"#,
    )
    .expect("a reply with every new field");
    assert_eq!(reply.status, Some(429));
    assert_eq!(reply.headers["retry-after-ms"], "1500");
    assert_eq!(reply.refusal.as_deref(), Some("no"));
    assert_eq!(reply.finish_reason.as_deref(), Some("content_filter"));
    let served = reply.served.expect("served");
    assert_eq!(served.service_tier.as_deref(), Some("flex"));
    assert!(reply.disconnect);
    assert_eq!(reply.assert.min_gap_ms, Some(100));
}

#[test]
fn a_misspelled_key_is_an_error_not_a_silent_no_op() {
    assert!(serde_saphyr::from_str::<Reply>("refusel: no").is_err());
    assert!(serde_saphyr::from_str::<Reply>("served: { modle: x }").is_err());
    assert!(serde_saphyr::from_str::<Reply>("assert: { min_gap: 1 }").is_err());
}
