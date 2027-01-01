//! What putting a session behind a connection costs: how long one piece of a reply
//! takes to reach a client, and how long joining a long session takes. Both ends are in
//! this process, over a real Unix socket pair. The scenarios are listed in
//! `spec/tech/quality.md` under Performance targets.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, criterion_main};
use servo_agent_core::connection::{
    Client, Connected, FromHost, GREETING, HostSaid, Incoming, Lane, Outbound, RawHost, Reader,
    Server, pass_call, pass_reply, pass_tell,
};
use servo_agent_core::{Children, Emitter, Fanout, StoredLog, fold, start};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello, Open};
use servo_agent_plugin_sdk::protocol::rpc::InSession;
use servo_agent_plugin_sdk::testing::{FakeManager, FakeSession};
use servo_agent_plugin_sdk::{
    EventSink, FrontendHost, ReqId, SessionId, StreamItem, TransientPayload,
};
use tokio::net::UnixStream;

use common::{Scripted, created, fanout, long_log, resumed};

fn served(log: &StoredLog, id: &SessionId) -> (Server, Arc<Fanout>) {
    let fanout = fanout(log.events.clone());
    let provider = Arc::new(Scripted { deltas: 1 });
    let session = resumed(id, log, Arc::clone(&fanout), provider);
    let hosted = Arc::new(FakeSession::new(fold));
    let started = start(session, hosted, Children::new(), Arc::clone(&fanout));
    let frontend = FrontendHost::new(Arc::new(FakeManager::new(fold)));
    (Server::new(started.session, frontend, "bench"), fanout)
}

async fn join(server: &Server) -> (Client, FromHost) {
    let (near, far) = UnixStream::pair().expect("a socket pair");
    let server = server.clone();
    tokio::spawn(async move { server.attach(far).await });
    let hello = Hello::new(ClientKind::Surface, "bench");
    let Ok(Connected::Ready {
        client, from_host, ..
    }) = Client::over(near, hello).await
    else {
        panic!("both ends are this build");
    };
    (client, from_host)
}

/// What an app hears of the session, which `servo rpc` passes on as this does.
async fn passed_on(server: &Server) -> Reader<UnixStream> {
    let (near, far) = UnixStream::pair().expect("a socket pair");
    let server = server.clone();
    tokio::spawn(async move { server.attach(far).await });
    let hello = Hello::new(ClientKind::Surface, "bench");
    let host = RawHost::greet(near, &hello).await.expect("it answers");
    let open = pass_call(GREETING + 1, "open", &Open::default()).expect("it is written");
    host.to_host.push(Lane::Ordered, open);
    let (app, out) = UnixStream::pair().expect("a socket pair");
    let to_app = Outbound::new();
    let writes = to_app.clone();
    tokio::spawn(async move { writes.write_to(out).await });
    let mut from_host = host.from_host;
    tokio::spawn(async move {
        // The connection is there for as long as somebody has this end.
        let _to_host = host.to_host;
        while let Ok(Some(said)) = from_host.next().await {
            let line = match said {
                Incoming::Tell { method, params } => {
                    let inside = InSession::new("s1", params);
                    pass_tell(&format!("session.{method}"), &inside).expect("it is written")
                }
                Incoming::Reply { id, result } => pass_reply(id, &result),
                _ => continue,
            };
            to_app.push(Lane::Ordered, line);
        }
    });
    let mut app = Reader::new(app, 1024 * 1024);
    while !matches!(
        app.next().await.expect("read").expect("it is there"),
        Incoming::Reply { .. }
    ) {}
    app
}

fn piece() -> TransientPayload {
    TransientPayload::ModelDelta {
        req_id: ReqId::from("req_1".to_owned()),
        block: None,
        reasoning: None,
        text: Some("word ".to_owned()),
        tool_call_delta: None,
        opaque: None,
    }
}

fn connection(c: &mut Criterion) {
    let id = SessionId::from("01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut group = c.benchmark_group("connection");

    let log = StoredLog::new(vec![created(&id)]);
    group.bench_function("piece", |b| {
        b.iter_custom(|pieces| {
            runtime.block_on(async {
                let (server, fanout) = served(&log, &id);
                let (client, mut from_host) = join(&server).await;
                client.call(Open::default()).await.expect("it opens");
                let emitter = Emitter::new(fanout as Arc<dyn EventSink>);
                let mut spent = Duration::ZERO;
                for _ in 0..pieces {
                    let said = Instant::now();
                    emitter.transient(piece());
                    while !matches!(
                        from_host.next().await.expect("the host is there"),
                        HostSaid::Event(StreamItem::Event { .. })
                    ) {}
                    spent += said.elapsed();
                }
                spent
            })
        });
    });

    group.bench_function("piece_passed_on", |b| {
        b.iter_custom(|pieces| {
            runtime.block_on(async {
                let (server, fanout) = served(&log, &id);
                let mut app = passed_on(&server).await;
                let emitter = Emitter::new(fanout as Arc<dyn EventSink>);
                let mut spent = Duration::ZERO;
                for _ in 0..pieces {
                    let said = Instant::now();
                    emitter.transient(piece());
                    while !matches!(
                        app.next().await.expect("read").expect("it is there"),
                        Incoming::Tell { method, .. } if method == "session.event"
                    ) {}
                    spent += said.elapsed();
                }
                spent
            })
        });
    });

    let log = StoredLog::new(long_log(&id));
    let (server, _fanout) = runtime.block_on(async { served(&log, &id) });
    group.sample_size(50);
    group.bench_function("attach_10k_rows", |b| {
        b.iter(|| {
            runtime.block_on(async {
                let (client, _from_host) = join(&server).await;
                client.call(Open::default()).await.expect("it opens")
            })
        });
    });
    group.finish();
}

criterion_group!(benches, connection);
criterion_main!(benches);
