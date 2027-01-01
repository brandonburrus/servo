//! What the owner's widgets show, over a connection.

use super::remote::eventually;
use super::*;
use servo_agent_core::connection::{Connected, RemoteSession};
use servo_agent_plugin_sdk::protocol::connection::ReadWidgetPage;
use servo_agent_plugin_sdk::{
    SessionDriver as _, ShownWidget, WidgetAnswer, WidgetPage, WidgetPiece, WidgetPlace, Widgets,
};

/// One widget. It counts how often it was looked at, and can be pressed.
#[derive(Default)]
struct Counts(AtomicU32);

#[async_trait]
impl Widgets for Counts {
    fn shown(&self, _: &Arc<dyn SessionHandle>) -> Vec<ShownWidget> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let row = vec![WidgetPiece::text("3 failed", None)];
        vec![ShownWidget::new("ci", WidgetPlace::Top).with_line(vec![row])]
    }

    async fn press(
        &self,
        _: Arc<dyn SessionHandle>,
        widget: &str,
        id: &str,
    ) -> Result<WidgetAnswer> {
        match (widget, id) {
            ("ci", "again") => {
                let mut answer = WidgetAnswer::default();
                answer.text = Some("Asked again".to_owned());
                Ok(answer)
            }
            _ => Err(Error::Other(format!("{widget} is not on"))),
        }
    }

    fn page(&self, _: &dyn SessionHandle, widget: &str) -> Result<WidgetPage> {
        match widget {
            "ci" => Ok(WidgetPage::new("3 failed", Vec::new())),
            _ => Err(Error::Invalid(format!("{widget} has no page here"))),
        }
    }
}

async fn joins(host: &Host, draws: bool) -> Arc<RemoteSession> {
    let (stream, _left) = host.accept();
    let hello = Hello::new(ClientKind::Surface, "1.2.3").with_widgets(draws);
    let connected = Client::over(stream, hello).await.expect("it is greeted");
    RemoteSession::join(connected).await.expect("it is joined")
}

#[tokio::test]
async fn a_surface_that_draws_widgets_is_told_what_they_show_and_presses_their_buttons() {
    let counts = Arc::new(Counts::default());
    let host = Host::with(Contributed {
        widgets: Some(Arc::clone(&counts) as Arc<dyn Widgets>),
        ..Contributed::default()
    });
    let session = joins(&host, true).await;
    eventually("the widget shows", || !session.widgets().is_empty()).await;
    let shown = session.widgets();
    assert_eq!((shown.len(), shown[0].name.as_str()), (1, "ci"));
    assert_eq!(shown[0].line, [[WidgetPiece::text("3 failed", None)]]);

    let answer = session.press_widget("ci", "again").await.expect("it says");
    assert_eq!(answer.text.as_deref(), Some("Asked again"));
    let refused = session.press_widget("other", "again").await;
    let why = refused.expect_err("there is none").to_string();
    assert!(why.contains("other is not on"), "{why}");
}

#[tokio::test]
async fn the_page_of_a_widget_is_read_when_a_surface_asks() {
    let host = Host::with(Contributed {
        widgets: Some(Arc::new(Counts::default())),
        ..Contributed::default()
    });
    let (stream, _left) = host.accept();
    let hello = Hello::new(ClientKind::Surface, "1.2.3").with_widgets(true);
    let connected = Client::over(stream, hello).await.expect("it is greeted");
    let Connected::Ready { client, .. } = connected else {
        panic!("they speak the same protocol");
    };
    let page = client
        .call(ReadWidgetPage::new("ci"))
        .await
        .expect("a page");
    assert_eq!(page.summary, "3 failed");
    let refused = client.call(ReadWidgetPage::new("other")).await;
    let why = refused.expect_err("there is none").to_string();
    assert!(why.contains("other has no page"), "{why}");
}

/// Being asked is what starts them.
#[tokio::test]
async fn nothing_is_asked_of_widgets_for_a_surface_that_does_not_draw_them() {
    let counts = Arc::new(Counts::default());
    let host = Host::with(Contributed {
        widgets: Some(Arc::clone(&counts) as Arc<dyn Widgets>),
        ..Contributed::default()
    });
    let session = joins(&host, false).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(session.widgets(), []);
    assert_eq!(counts.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_session_without_widgets_says_so() {
    let session = joins(&Host::start(), true).await;
    assert_eq!(session.widgets(), []);
    let refused = session.press_widget("ci", "again").await;
    let why = refused.expect_err("there are none").to_string();
    assert!(why.contains("no widgets"), "{why}");
}
