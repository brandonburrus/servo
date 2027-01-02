//! A host whose every word the test writes, for what a real one would say only by chance
//! or not at all.

use servo_agent_core::connection::RemoteSession;

use super::*;

/// The host's end of one connection.
pub(super) struct Scripted {
    far: BufReader<DuplexStream>,
}

impl Scripted {
    /// Greet a remote session and let it join a session that has said nothing yet.
    pub(super) async fn join() -> (Self, Arc<RemoteSession>) {
        let (near, far) = tokio::io::duplex(64 * 1024);
        let joining = tokio::spawn(async move {
            let hello = Hello::new(ClientKind::Surface, "1.2.3");
            let connected = Client::over(near, hello).await.expect("it is greeted");
            RemoteSession::join(connected).await.expect("it is joined")
        });
        let mut host = Self {
            far: BufReader::new(far),
        };
        let hello = host.asked("hello").await;
        let welcome = serde_json::json!({
            "protocol": 10, "version": "1.2.3", "session_id": "sess_scripted",
            "running": {"turn": false, "queued": 0, "jobs": 0},
        });
        host.answer(&hello, welcome).await;
        let open = host.asked("open").await;
        host.answer(&open, moment(0, &[])).await;
        let session = soon("it is joined", joining).await.unwrap();
        (host, session)
    }

    /// The next call, which has to be of `method`.
    pub(super) async fn asked(&mut self, method: &str) -> serde_json::Value {
        let call = self.next(method).await;
        assert_eq!(call["method"], method, "{call}");
        call
    }

    /// The next message, which has to be the answer to the host's call `id`.
    pub(super) async fn answered(&mut self, id: u64) -> serde_json::Value {
        let answer = self.next("an answer").await;
        assert_eq!((&answer["id"], answer.get("method")), (&id.into(), None));
        answer
    }

    async fn next(&mut self, what: &str) -> serde_json::Value {
        let mut line = String::new();
        let read = soon(what, self.far.read_line(&mut line)).await.unwrap();
        assert!(read > 0, "the client left before {what}");
        serde_json::from_str(&line).unwrap()
    }

    /// Write `lines` at once, so that the client reads them in one go.
    pub(super) async fn say(&mut self, lines: &[serde_json::Value]) {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        self.far.write_all(text.as_bytes()).await.unwrap();
    }

    pub(super) async fn answer(&mut self, call: &serde_json::Value, result: serde_json::Value) {
        self.say(&[answer(call, result)]).await;
    }
}

pub(super) fn answer(call: &serde_json::Value, result: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"jsonrpc": "2.0", "id": call["id"], "result": result})
}

pub(super) fn tell(method: &str, params: serde_json::Value) -> serde_json::Value {
    serde_json::json!({"jsonrpc": "2.0", "method": method, "params": params})
}

/// A committed event with nothing in it but its place in the log.
pub(super) fn logged(seq: u64) -> serde_json::Value {
    serde_json::json!({
        "type": "warning", "seq": seq, "time": "1970-01-01T00:00:00.000Z",
        "code": "test", "message": format!("event {seq}"),
    })
}

/// The answer to `open` of a log that ends at `position` and gives `events` of it.
pub(super) fn moment(position: u64, events: &[u64]) -> serde_json::Value {
    let page: Vec<_> = events.iter().map(|seq| logged(*seq)).collect();
    let more = events.first().map_or(position > 0, |first| *first > 1);
    serde_json::json!({
        "page": {"events": page, "more": more},
        "live": [], "waiting": [], "queue": [], "position": position,
    })
}
