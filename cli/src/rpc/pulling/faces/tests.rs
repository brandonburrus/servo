use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use serde_json::json;
use servo_agent_plugin_sdk::GitHubProblem;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

/// A GitHub whose pictures are `bytes`.
struct Hub {
    bytes: Result<&'static [u8], GitHubProblem>,
    asked: AtomicUsize,
}

impl Hub {
    fn with(bytes: Result<&'static [u8], GitHubProblem>) -> Self {
        let asked = AtomicUsize::new(0);
        Self { bytes, asked }
    }
}

fn shop() -> GitHubRepository {
    GitHubRepository::new("github.com", "you", "shop").expect("a repository")
}

#[async_trait]
impl GitHubReader for Hub {
    async fn repository(&self) -> Option<GitHubRepository> {
        Some(shop())
    }

    async fn get(&self, _: &str) -> Result<Value, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }

    async fn query(&self, _: &str, _: Option<u64>) -> Result<Value, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }

    async fn job_log(&self, _: u64, _: usize) -> Result<String, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }

    async fn face(&self, address: &str, _: usize) -> Result<Vec<u8>, GitHubProblem> {
        assert_eq!(address, "https://a/sam");
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.bytes.clone().map(<[u8]>::to_vec)
    }
}

fn knowing() -> Faces {
    let faces = Faces::default();
    let said = json!({"author": {"login": "sam", "avatarUrl": "https://a/sam"},
        "all": [{"login": "app[bot]", "avatar_url": "https://a/sam"}, {"login": "bare"}]});
    assert_eq!(faces.learned(&shop(), said.clone()), said);
    faces
}

#[tokio::test(start_paused = true)]
async fn whoever_github_named_has_a_picture_that_is_read_once() {
    let hub = Hub::with(Ok(PNG));
    let faces = knowing();
    for login in ["sam", "app", "sam"] {
        let face = faces.get(&hub, login).await;
        assert_eq!(face.media_type.as_deref(), Some("image/png"), "{login}");
        assert_eq!(face.data_b64, Some(BASE64.encode(PNG)));
    }
    assert_eq!(hub.asked.load(Ordering::Relaxed), 1);
    // Nothing is asked about a login that no answer named.
    for login in ["bare", "https://a/sam", "SAM"] {
        assert_eq!(faces.get(&hub, login).await, Face::default(), "{login}");
    }
    faces.forget();
    assert_eq!(faces.get(&hub, "sam").await, Face::default());
    assert_eq!(hub.asked.load(Ordering::Relaxed), 1);
}

#[tokio::test(start_paused = true)]
async fn what_is_no_picture_is_none_and_soon_asked_for_again() {
    let others: [Result<&[u8], GitHubProblem>; 3] = [
        Err(GitHubProblem::TimedOut),
        Ok(b"<svg onload=\"x\"/>"),
        Ok(b"%PDF-1.7"),
    ];
    for bytes in others {
        let hub = Hub::with(bytes);
        let faces = knowing();
        assert_eq!(faces.get(&hub, "sam").await, Face::default());
        faces.get(&hub, "sam").await;
        assert_eq!(hub.asked.load(Ordering::Relaxed), 1);
        tokio::time::advance(FAILED).await;
        faces.get(&hub, "sam").await;
        assert_eq!(hub.asked.load(Ordering::Relaxed), 2);
    }
}
