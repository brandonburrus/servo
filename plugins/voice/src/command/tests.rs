use std::sync::Mutex;

use axum::Router;
use axum::http::StatusCode;
use servo_agent_plugin_sdk::testing::FakeSession;
use servo_agent_plugin_sdk::{CommandDoc, Sessions, SwitchTo, Switched};
use sha2::{Digest as _, Sha256};

use super::*;
use crate::download::{Artifact, hex};
use crate::models::Model;
use crate::settings::Settings;
use crate::setup::ModelStatus;

/// A surface that writes down what it is told, and picks one row.
#[derive(Default)]
struct Surface {
    picks: Option<usize>,
    said: Mutex<Vec<String>>,
}

impl Surface {
    fn say(&self, line: String) {
        self.said.lock().unwrap().push(line);
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut self.said.lock().unwrap())
    }
}

#[async_trait::async_trait]
impl FrontendServices for Surface {
    fn print(&self, markdown: &str) {
        self.say(markdown.to_owned());
    }

    fn warn(&self, warning: &Warning) {
        self.say(format!("warn: {}", warning.message));
    }

    fn notice(&self, _: NoticeKind, message: &str) {
        self.say(format!("notice: {message}"));
    }

    async fn ask(&self, _: &str) -> Result<String> {
        unreachable!()
    }

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        let rows: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        self.say(format!("pick: {title} [{}]", rows.join(", ")));
        Ok(self.picks)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!()
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        unreachable!()
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        unreachable!()
    }

    fn dictate(&self) -> Result<()> {
        self.say("dictate".to_owned());
        Ok(())
    }

    fn quit(&self) {
        unreachable!()
    }
}

async fn serve(status: StatusCode) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new().fallback(move || async move { (status, "weights") });
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}/")
}

async fn setup(home: &std::path::Path, status: StatusCode) -> Arc<Setup> {
    let url = serve(status).await;
    let file = |name: &str| Artifact {
        name: name.to_owned(),
        url: url.clone(),
        bytes: 7,
        sha256: hex(&Sha256::digest("weights")),
        archive: false,
    };
    let kit = Kit {
        program: file("program"),
        model: Model {
            name: "a-model",
            license: "A License",
            page: "https://example.com/a-model",
            file: file("model"),
        },
    };
    Arc::new(Setup::new(
        Settings::default(),
        Some(kit),
        home.join("voice"),
    ))
}

async fn voice(setup: &Arc<Setup>, surface: &Surface) -> Result<()> {
    let session = Arc::new(FakeSession::new(|_| unreachable!("nobody asks")));
    VoiceCommand(Arc::clone(setup))
        .run("", surface, session)
        .await
}

async fn fetched(setup: &Arc<Setup>) {
    while setup.percent().is_some() {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn the_first_time_it_asks_then_downloads_then_records() {
    let home = tempfile::tempdir().unwrap();
    let setup = setup(home.path(), StatusCode::OK).await;
    let surface = Surface {
        picks: Some(0),
        ..Surface::default()
    };
    voice(&setup, &surface).await.unwrap();
    let said = surface.said();
    assert!(said[0].contains("a-model, 1 MB, under the A License: https://example.com/a-model"));
    assert_eq!(
        said[1],
        "pick: Download the voice model? [Download 1 MB, Not now]"
    );
    fetched(&setup).await;
    let status = ModelStatus(Arc::clone(&setup));
    assert_eq!(
        servo_agent_plugin_sdk::StatusContribution::status(&status).as_deref(),
        Some("Voice input is ready")
    );
    voice(&setup, &surface).await.unwrap();
    assert_eq!(surface.said(), ["dictate"]);
}

#[tokio::test]
async fn declining_downloads_nothing_and_asks_again_next_time() {
    let home = tempfile::tempdir().unwrap();
    let setup = setup(home.path(), StatusCode::OK).await;
    for picks in [Some(1), None] {
        let surface = Surface {
            picks,
            ..Surface::default()
        };
        voice(&setup, &surface).await.unwrap();
        let said = surface.said();
        assert!(said[1].starts_with("pick: "));
        assert!(said[2].starts_with("notice: Voice input stays off"));
        assert_eq!(setup.percent(), None);
    }
    assert!(!home.path().join("voice").exists());
}

#[tokio::test]
async fn a_download_that_failed_is_explained_before_it_is_offered_again() {
    let home = tempfile::tempdir().unwrap();
    let setup = setup(home.path(), StatusCode::FORBIDDEN).await;
    let surface = Surface {
        picks: Some(0),
        ..Surface::default()
    };
    voice(&setup, &surface).await.unwrap();
    assert_eq!(surface.said().len(), 2);
    fetched(&setup).await;
    let status = ModelStatus(Arc::clone(&setup));
    assert_eq!(
        servo_agent_plugin_sdk::StatusContribution::status(&status).as_deref(),
        Some("The voice model did not download, run /voice")
    );
    voice(&setup, &surface).await.unwrap();
    assert_eq!(
        surface.said()[0],
        "warn: The voice model is not installed: the server answered 403 Forbidden"
    );
}

#[test]
fn macos_users_are_told_who_gets_the_microphone() {
    let kit = Kit::of(crate::settings::Language::English).expect("a kit for this machine");
    assert!(offer(&kit, true).contains("gives the microphone to your terminal app"));
    assert!(!offer(&kit, false).contains("macOS"));
    assert!(offer(&kit, false).contains("700 MB, under the NVIDIA Open Model License"));
}

#[test]
fn every_failure_says_what_to_do() {
    for (error, why) in [
        (FetchError::Network("timed out".to_owned()), "timed out"),
        (
            FetchError::Changed("model".to_owned()),
            "model is not the file",
        ),
        (
            FetchError::Disk(std::io::ErrorKind::StorageFull.into()),
            "no storage space",
        ),
    ] {
        let warning = said(&error);
        assert!(warning.message.contains(why), "{}", warning.message);
        assert!(warning.hint.contains("Download again"));
    }
}
