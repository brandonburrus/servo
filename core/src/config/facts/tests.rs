use std::time::SystemTime;

use serde_json::{Map, Value, json};

use super::super::{KeySource, ModelListing};
use super::*;

/// The facts about `p/m` when its endpoint lists `listed` and the catalog has the
/// entry `cataloged`.
fn settled(listed: Option<ListedModel>, cataloged: Value) -> KnownFacts {
    probed(listed, Rejections::default(), cataloged)
}

/// [`settled`], when a probe found `rejections`.
fn probed(listed: Option<ListedModel>, rejections: Rejections, cataloged: Value) -> KnownFacts {
    let dir = tempfile::tempdir().expect("a temp dir");
    let listings = ModelListings::under_home(&BTreeMap::from([(
        "SERVO_HOME".to_owned(),
        dir.path().display().to_string(),
    )]));
    let endpoint = Endpoint {
        api: "chat_completions".to_owned(),
        base_url: "https://h.test/v1".to_owned(),
        key: KeySource::Env("K".to_owned()),
        extra_body: Map::new(),
        headers: BTreeMap::new(),
    };
    if let Some(listed) = listed {
        let listing = ModelListing::new(Some(vec![listed]), SystemTime::now());
        listings.save(&endpoint, &listing).expect("saves");
    }
    listings
        .save_rejections(&endpoint, "m", rejections)
        .expect("saves");
    let catalog = json!({"p": {"models": {"m": cataloged}}}).to_string();
    let catalog = ModelCatalog::from_catalog(&catalog, 1).expect("a catalog");
    known(
        &catalog,
        &listings,
        ("p", &ProviderConfig::default()),
        Some(&endpoint),
        "m",
    )
}

fn listed() -> ListedModel {
    ListedModel::new("m")
}

fn levels(names: &[&str]) -> Vec<ReasoningEffort> {
    names
        .iter()
        .map(|name| name.parse().expect("a level"))
        .collect()
}

use FactSource::{Catalog, Endpoint as Listed};

#[test]
fn the_smaller_limit_wins_and_names_who_stated_it() {
    let limits = json!({"limit": {"context": 200, "output": 20}});
    let facts = settled(
        Some(
            listed()
                .with_context_window(Some(100))
                .with_max_output_tokens(Some(30)),
        ),
        limits.clone(),
    );
    assert_eq!(facts.context_window, Some((100, Listed)));
    assert_eq!(facts.max_output_tokens, Some((20, Catalog)));

    let facts = settled(Some(listed()), limits);
    assert_eq!(facts.context_window, Some((200, Catalog)));
    let facts = settled(Some(listed().with_context_window(Some(100))), json!({}));
    assert_eq!(facts.context_window, Some((100, Listed)));
    assert_eq!(settled(None, json!({})), KnownFacts::default());
}

#[test]
fn the_endpoints_levels_come_before_the_catalogs() {
    let cataloged = json!({"reasoning_options": [{"type": "effort", "values": ["low", "high"]}]});
    let facts = settled(
        Some(listed().with_efforts(Some(levels(&["max"])))),
        cataloged.clone(),
    );
    assert_eq!(facts.efforts, Some((levels(&["max"]), Listed)));
    let facts = settled(
        Some(listed().with_efforts(Some(Vec::new()))),
        cataloged.clone(),
    );
    assert_eq!(facts.efforts, Some((Vec::new(), Listed)), "it takes none");
    let facts = settled(Some(listed()), cataloged);
    assert_eq!(facts.efforts, Some((levels(&["low", "high"]), Catalog)));
}

#[test]
fn an_input_is_refused_only_when_every_source_that_lists_inputs_leaves_it_out() {
    let text_only = json!({"modalities": {"input": ["text"]}});
    let facts = settled(
        Some(
            listed()
                .with_image_input(Some(true))
                .with_pdf_input(Some(false)),
        ),
        text_only.clone(),
    );
    assert_eq!(
        facts.refused_parts,
        BTreeMap::from([(Part::Pdf, Listed), (Part::Audio, Catalog)])
    );
    let facts = settled(
        Some(listed().with_image_input(Some(false))),
        json!({"modalities": {"input": ["text", "image", "pdf", "audio"]}}),
    );
    assert_eq!(facts.refused_parts, BTreeMap::new());
    assert_eq!(settled(None, text_only).refused_parts.len(), 3);
}

#[test]
fn one_yes_is_enough_for_a_schema_and_one_no_is_remembered() {
    let facts = settled(
        Some(listed().with_structured_output(Some(false))),
        json!({"structured_output": true}),
    );
    assert_eq!(facts.structured_output(), Some((true, Catalog)));
    assert_eq!(facts.refuses_schema, Some(Listed));
    let facts = settled(None, json!({"structured_output": false}));
    assert_eq!(facts.structured_output(), Some((false, Catalog)));
    assert_eq!(settled(None, json!({})).structured_output(), None);
}

#[test]
fn a_probe_is_believed_over_the_catalog_and_the_endpoints_list_over_a_probe() {
    let rejections = |efforts: &[&str]| Rejections {
        efforts: levels(efforts),
        params: vec![
            "response_format".to_owned(),
            "from a newer build".to_owned(),
        ],
    };
    let cataloged = json!({
        "reasoning_options": [{"type": "effort", "values": ["low", "high"]}],
        "structured_output": true,
    });
    let facts = probed(None, rejections(&["high"]), cataloged.clone());
    assert_eq!(facts.efforts, Some((levels(&["low"]), Catalog)));
    assert_eq!(facts.rejected_efforts, levels(&["high"]));
    assert_eq!(facts.structured_output(), Some((false, FactSource::Probe)));
    assert_eq!(
        facts.rejected_params,
        BTreeSet::from([RequestParam::ResponseFormat])
    );

    let facts = probed(None, rejections(&["low", "high"]), cataloged.clone());
    assert_eq!(facts.efforts, Some((Vec::new(), FactSource::Probe)));

    let published = listed()
        .with_efforts(Some(levels(&["high"])))
        .with_structured_output(Some(true));
    let facts = probed(Some(published), rejections(&["high"]), cataloged);
    assert_eq!(facts.efforts, Some((levels(&["high"]), Listed)));
    assert_eq!(facts.rejected_efforts, Vec::new());
    assert_eq!(facts.structured_output(), Some((true, Listed)));
}
