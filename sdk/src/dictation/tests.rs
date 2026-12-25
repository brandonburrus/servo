use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::{StreamExt, stream};

use super::*;

struct Said;

impl Dictation for Said {
    fn id(&self) -> &str {
        "said"
    }

    fn start(&self) -> Result<Recording> {
        let events = stream::iter([DictationEvent::Settled("hello".to_owned())]);
        Ok(Recording::new(events.boxed(), || {}))
    }
}

#[test]
fn a_source_toggles_and_needs_no_setup_unless_it_says_so() {
    let source: Arc<dyn Dictation> = Arc::new(Said);
    assert_eq!(source.record_mode(), RecordMode::Toggle);
    assert_eq!(source.setup(), None);
}

#[tokio::test]
async fn a_recording_says_its_events_and_then_ends() {
    let mut recording = Said.start().expect("a recording");
    assert_eq!(
        recording.next().await,
        Some(DictationEvent::Settled("hello".to_owned()))
    );
    assert_eq!(recording.next().await, None);
}

#[test]
fn a_recording_is_stopped_once() {
    let stops = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&stops);
    let mut recording = Recording::new(stream::pending().boxed(), move || {
        counted.fetch_add(1, Ordering::Relaxed);
    });
    recording.stop();
    recording.stop();
    assert_eq!(stops.load(Ordering::Relaxed), 1);
    assert_eq!(format!("{recording:?}"), "Recording { stopped: true, .. }");
}
