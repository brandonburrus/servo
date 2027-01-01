use std::sync::Mutex;

use servo_agent_plugin_sdk::{Answer, Decision, DecisionRequest, Error, ReqId};

use super::*;

/// Answers yes to the questions it was given, and keeps what it was asked.
struct Scripted {
    yes: Vec<&'static str>,
    asked: Mutex<Vec<DecisionRequest>>,
}

impl Scripted {
    fn saying(yes: &[&'static str]) -> Self {
        Self {
            yes: yes.to_vec(),
            asked: Mutex::default(),
        }
    }
}

#[async_trait]
impl Decider for Scripted {
    async fn decide(&self, request: DecisionRequest) -> Result<Decision> {
        let answers = request
            .questions
            .iter()
            .map(|question| {
                let yes = self.yes.contains(&question.id.as_str());
                Answer::new(question.id.clone(), yes, None)
            })
            .collect();
        self.asked.lock().expect("unlocked").push(request);
        Ok(Decision::new(answers, None, vec![ReqId::from("side_1")]))
    }
}

struct Silent;

#[async_trait]
impl Decider for Silent {
    async fn decide(&self, _request: DecisionRequest) -> Result<Decision> {
        Err(Error::Timeout("no answer".to_owned()))
    }
}

#[tokio::test]
async fn a_review_is_one_request_that_records_its_wording() {
    let decider = Scripted::saying(&["harm.publishes"]);
    let review = HarmReviewer
        .review(&ReviewRequest::new("npm publish"), &decider)
        .await
        .expect("it is answered");
    assert!(review.flagged);
    assert_eq!(
        review.reason.as_deref(),
        Some("it publishes or deploys something, and the user did not ask for that")
    );
    assert_eq!(review.wording, questions::WORDING);
    assert_eq!(review.decision.req_ids, [ReqId::from("side_1")]);
    let asked = decider.asked.lock().expect("unlocked");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].purpose, "review");
}

#[tokio::test]
async fn no_answer_is_no_review() {
    let review = HarmReviewer
        .review(&ReviewRequest::new("ls"), &Silent)
        .await;
    assert!(review.is_err());
}

#[tokio::test]
async fn it_registers_one_reviewer_and_takes_no_settings() {
    let mut registry = Registry::new(ID);
    let none = PluginConfig::new(serde_json::Map::new());
    plugin()
        .register(&mut registry, &none)
        .await
        .expect("it registers");
    assert_eq!(registry.into_contributions().reviewers().len(), 1);

    let mut settings = serde_json::Map::new();
    settings.insert("strict".to_owned(), true.into());
    let mut registry = Registry::new(ID);
    let refused = plugin()
        .register(&mut registry, &PluginConfig::new(settings))
        .await;
    assert!(refused.is_err());
}
