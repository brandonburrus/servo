use super::*;
use crate::testing::{World, until as eventually, widget};

/// A widget that runs in the background of a test.
struct Runs {
    says: mpsc::Sender<Say>,
    stop: watch::Sender<bool>,
    seen: Arc<Seen>,
    known: Known,
    ends: tokio::task::JoinHandle<Ended>,
    state: PathBuf,
}

fn runs(world: &World, more: &str, does: &str, gap: Duration) -> Runs {
    let folder = widget(more, does);
    let store = world.store();
    let files = store.approved("w", &folder.digest());
    folder.write(&files).unwrap();
    let state = store.writable("w");
    let run = crate::hub::widget_run(
        &folder.manifest,
        &store.whole("w"),
        &files,
        &state,
        &world.project(),
    );
    prepare(&run).unwrap();
    let (says, mut said) = mpsc::channel(8);
    let (stop, mut stopped) = watch::channel(false);
    let (seen, known) = (Arc::new(Seen::default()), Known::default());
    let host = Arc::clone(&world.host);
    let guard = store.whole("w").join("process-ses_1");
    let ends = {
        let (seen, known) = (Arc::clone(&seen), Arc::clone(&known));
        tokio::spawn(async move {
            let start = Start {
                host: &*host,
                run,
                manifest: &folder.manifest,
                reads: &folder.manifest.reads,
                known: &known,
                seen: &seen,
                gap,
                guard,
            };
            super::run(start, &mut said, &mut stopped).await
        })
    };
    Runs {
        says,
        stop,
        seen,
        known,
        ends,
        state,
    }
}

impl Runs {
    fn line(&self) -> String {
        let rows = self.seen.shows().line;
        rows.iter()
            .map(crate::rows::plain)
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn asks(&self, method: &'static str, params: Value) -> Result<Answer, String> {
        let (answer, answered) = oneshot::channel();
        let ask = Say::Ask {
            method,
            params,
            answer,
        };
        assert!(self.says.send(ask).await.is_ok());
        answered.await.unwrap()
    }
}

const LINE: &str = r#","line":"top""#;

async fn fails(more: &str, does: &str) -> String {
    let world = World::new();
    match runs(&world, more, does, GAP).ends.await.unwrap() {
        Ended::Failed(why) => why,
        Ended::Stopped => panic!("nobody told it to stop"),
    }
}

#[tokio::test]
async fn it_begins_draws_answers_and_ends() {
    let world = World::new();
    let does = r#"
  case $method in
    initialize) printf %s "$line" > "$(printf %s "$line" | sed 's/.*"state":"\([^"]*\)".*/\1/')/hello" ;;
    tick) show '{"line":["ticks"]}' ;;
    press) printf '{"id":%s,"result":{"text":"Skipped","fill":"Why?"}}\n' "$id"; id= ;;
    slash.run) printf '{"id":%s,"error":{"message":"no such\\u001b[31m job"}}\n' "$id"; id= ;;
  esac"#;
    let runs = runs(&world, LINE, does, Duration::ZERO);
    eventually("it draws", || runs.line() == "ticks").await;
    let hello = std::fs::read_to_string(runs.state.join("hello")).unwrap();
    // It is not told where the project is, because it did not ask to read it.
    assert!(hello.contains(r#""project":null"#), "{hello}");
    let answer = runs.asks("press", json!({"id": "skip"})).await.unwrap();
    assert_eq!(answer.text.as_deref(), Some("Skipped"));
    assert_eq!(answer.fill.as_deref(), Some("Why?"));
    let refused = runs.asks("slash.run", json!({"args": ""})).await;
    assert_eq!(refused, Err("no such job".to_owned()));
    assert_ne!(runs.seen.pid.load(Ordering::Relaxed), 0);
    runs.stop.send_replace(true);
    assert_eq!(runs.ends.await.unwrap(), Ended::Stopped);
    assert!(!world.store().whole("w").join("process-ses_1").exists());
}

/// What was true before it began comes first, and only what it reads.
#[tokio::test]
async fn it_is_told_what_is_known_once_it_is_ready() {
    let world = World::new();
    let does = r#"  [ "$method" = initialize ] && sleep 0.2
  [ "$method" = usage.changed ] && show '{"line":["used"]}'
  [ "$method" = costs ] && show '{"line":["costs"]}'"#;
    let runs = runs(
        &world,
        r#","line":"top","reads":["usage"]"#,
        does,
        Duration::ZERO,
    );
    {
        let mut known = runs.known.lock().unwrap();
        known.insert("usage.changed", json!({"input_tokens": 1}));
        known.insert("costs", json!({}));
    }
    eventually("it is told", || runs.line() == "used").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(runs.line(), "used");
}

#[tokio::test]
async fn what_it_prints_too_often_is_drawn_seldom_and_ends_as_the_last() {
    let world = World::new();
    let does = r#"  if [ "$method" = tick ]; then
    i=0; while [ $i -lt 150 ]; do i=$((i+1)); show "{\"line\":[\"$i\"]}"; done
  fi"#;
    let runs = runs(&world, LINE, does, Duration::from_millis(250));
    let mut drawn = Vec::new();
    eventually("the last", || {
        let line = runs.line();
        if drawn.last() != Some(&line) {
            drawn.push(line.clone());
        }
        line == "150"
    })
    .await;
    assert!(drawn.len() <= 4, "{drawn:?}");
}

/// One that never stops printing is read slowly, and still ends when it is told to.
#[tokio::test]
async fn a_flood_does_not_get_in() {
    let world = World::new();
    let does = r#"  if [ "$method" = tick ]; then while :; do show '{"line":["more"]}'; done; fi"#;
    let runs = runs(&world, LINE, does, Duration::ZERO);
    eventually("it draws", || runs.line() == "more").await;
    runs.stop.send_replace(true);
    let ends = tokio::time::timeout(Duration::from_secs(5), runs.ends).await;
    assert_eq!(ends.unwrap().unwrap(), Ended::Stopped);
}

#[tokio::test]
async fn one_that_hangs_fails() {
    let world = World::new();
    let runs = runs(&world, LINE, r#"  [ "$method" = press ] && sleep 60"#, GAP);
    let (answer, answered) = oneshot::channel();
    let ask = Say::Ask {
        method: "press",
        params: json!({"id": "x"}),
        answer,
    };
    assert!(runs.says.send(ask).await.is_ok());
    assert_eq!(
        runs.ends.await.unwrap(),
        Ended::Failed("did not answer for 2 seconds".to_owned())
    );
    assert!(answered.await.is_err());
}

#[tokio::test]
async fn one_that_takes_too_much_memory_fails() {
    let world = World::new();
    let runs = runs(&world, LINE, "", GAP);
    runs.seen.too_big.notify_one();
    let ended = runs.ends.await.unwrap();
    assert_eq!(
        ended,
        Ended::Failed("used more than 256 MB of memory".to_owned())
    );
}

#[tokio::test]
async fn it_says_why_one_failed() {
    let (crashes, exits, silent, noise, wrong, long, refuses, strange) = tokio::join!(
        fails(LINE, "  echo 'KeyError: \"x\"' >&2; exit 1"),
        fails(LINE, "  exit 3"),
        fails(LINE, "  exit 0"),
        fails(LINE, "  echo hello there"),
        fails(LINE, r#"  show '{"lines":[]}'"#),
        fails(LINE, "  head -c 300000 /dev/zero | tr '\\0' x"),
        fails(
            LINE,
            r#"  printf '{"id":1,"error":{"message":"no python"}}\n'; id="#
        ),
        fails(LINE, r#"  printf '{"method":"ask"}\n'"#),
    );
    assert_eq!(crashes, "stopped with KeyError: \"x\"");
    assert_eq!(exits, "stopped with exit code 3");
    assert!(
        silent.contains("has to go on reading its input"),
        "{silent}"
    );
    assert_eq!(
        noise,
        "printed something else than Servo reads: \"hello there\""
    );
    assert_eq!(
        wrong,
        "showed something that can't be drawn: show has no `lines`"
    );
    assert_eq!(long, "printed a line of more than 256 KiB");
    assert_eq!(refuses, "could not begin: no python");
    assert!(strange.contains("`show` is the only one"), "{strange}");
}

#[test]
fn lines_are_cut_where_they_end() {
    let mut lines = Lines::default();
    lines.feed(b"on").unwrap();
    assert_eq!(lines.next(), None);
    lines.feed(b"e\ntwo\nthr").unwrap();
    assert_eq!(lines.next().unwrap(), b"one");
    assert_eq!(lines.next().unwrap(), b"two");
    assert_eq!(lines.next(), None);
    lines.feed(&vec![b'x'; LINE_MOST]).unwrap_err();
}

#[test]
fn a_line_is_a_call_an_answer_or_nothing() {
    assert!(matches!(heard(b"  "), Ok(Heard::Nothing)));
    assert!(matches!(
        heard(br#"{"method":"show"}"#),
        Ok(Heard::Show(Value::Null))
    ));
    assert!(matches!(
        heard(br#"{"id":3,"result":{}}"#),
        Ok(Heard::Answer(3, Ok(_)))
    ));
    assert!(matches!(
        heard(br#"{"id":3,"error":{}}"#),
        Ok(Heard::Answer(3, Err(_)))
    ));
    for (line, why) in [
        (&b"[1]"[..], "is no object"),
        (b"{}", "neither a method nor an id"),
        (b"\x1b[31mred", "\"red\""),
    ] {
        let said = heard(line).unwrap_err();
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn it_hears_only_what_it_reads() {
    assert!(wants(&[Reads::Output], "command.ended"));
    assert!(wants(&[Reads::Turns], "turn.started"));
    assert!(!wants(&[Reads::Turns], "message"));
    assert!(!wants(&[Reads::Project], "files.changed"));
    assert!(!wants(&[Reads::Messages], "anything"));
}
