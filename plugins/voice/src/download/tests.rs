use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use tempfile::TempDir;

use super::*;

const TEXT: &[u8] = b"the weights of a very small model";

/// What a server does with a request that asks for the rest of a file.
#[derive(Clone, Copy, PartialEq)]
enum Ranges {
    Honours,
    Ignores,
    /// It answers with a range, but not the one that was asked for.
    Shifts,
}

#[derive(Clone)]
struct Server {
    body: &'static [u8],
    ranges: Ranges,
    status: StatusCode,
    asked: Arc<Mutex<Vec<Option<String>>>>,
}

impl Server {
    fn of(body: &'static [u8], ranges: Ranges) -> Self {
        Self {
            body,
            ranges,
            status: StatusCode::OK,
            asked: Arc::default(),
        }
    }

    /// Serve, and give back the address.
    async fn up(&self) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new().fallback(answer).with_state(self.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{address}/model")
    }

    fn asked(&self) -> Vec<Option<String>> {
        self.asked.lock().unwrap().clone()
    }
}

async fn answer(State(server): State<Server>, headers: HeaderMap) -> axum::response::Response {
    let range = headers
        .get("range")
        .map(|range| range.to_str().unwrap().to_owned());
    server.asked.lock().unwrap().push(range.clone());
    let from = range.and_then(|range| {
        let from = range.strip_prefix("bytes=")?.strip_suffix('-')?;
        from.parse::<usize>().ok()
    });
    match (from, server.ranges) {
        (Some(from), Ranges::Honours | Ranges::Shifts) => {
            let from = from - usize::from(server.ranges == Ranges::Shifts);
            let end = server.body.len();
            let said = format!("bytes {from}-{}/{end}", end - 1);
            let headers = [("content-range", said)];
            (StatusCode::PARTIAL_CONTENT, headers, &server.body[from..]).into_response()
        }
        _ => (server.status, server.body).into_response(),
    }
}

fn artifact(url: String) -> Artifact {
    Artifact {
        name: "model.bin".to_owned(),
        url,
        bytes: TEXT.len() as u64,
        sha256: hex(&Sha256::digest(TEXT)),
        archive: false,
    }
}

fn store() -> (TempDir, Store) {
    let home = tempfile::tempdir().unwrap();
    let store = Store::new(home.path().join("models/voice"));
    (home, store)
}

async fn fetch(store: &Store, artifact: &Artifact) -> Result<u64, FetchError> {
    let progress = Progress::default();
    let artifacts = std::slice::from_ref(artifact);
    store.fetch(&Client::new(), artifacts, &progress).await?;
    Ok(progress.percent(artifact.bytes))
}

/// Leave `bytes` as an earlier try would have.
fn leave(store: &Store, bytes: &[u8]) {
    std::fs::create_dir_all(&store.dir).unwrap();
    std::fs::write(store.dir.join("model.bin.part"), bytes).unwrap();
}

fn left(store: &Store) -> bool {
    store.dir.join("model.bin.part").exists()
}

#[tokio::test]
async fn a_file_takes_its_name_once_it_was_checked_and_is_fetched_once() {
    let server = Server::of(TEXT, Ranges::Honours);
    let (_home, store) = store();
    let model = artifact(server.up().await);
    assert!(!store.has(std::slice::from_ref(&model)));
    assert_eq!(fetch(&store, &model).await.unwrap(), 100);
    assert!(store.has(std::slice::from_ref(&model)));
    assert_eq!(std::fs::read(store.path(&model)).unwrap(), TEXT);
    assert!(!left(&store));
    fetch(&store, &model).await.unwrap();
    assert_eq!(server.asked(), [None]);
}

#[tokio::test]
async fn an_interrupted_download_goes_on_from_where_it_was() {
    let server = Server::of(TEXT, Ranges::Honours);
    let (_home, store) = store();
    leave(&store, &TEXT[..10]);
    let model = artifact(server.up().await);
    fetch(&store, &model).await.unwrap();
    assert_eq!(std::fs::read(store.path(&model)).unwrap(), TEXT);
    assert_eq!(server.asked(), [Some("bytes=10-".to_owned())]);
}

#[tokio::test]
async fn a_server_that_sends_everything_again_is_taken_from_the_start() {
    let server = Server::of(TEXT, Ranges::Ignores);
    let (_home, store) = store();
    leave(&store, b"something longer than nothing");
    let model = artifact(server.up().await);
    fetch(&store, &model).await.unwrap();
    assert_eq!(std::fs::read(store.path(&model)).unwrap(), TEXT);
}

#[tokio::test]
async fn a_range_that_was_not_asked_for_is_refused() {
    let server = Server::of(TEXT, Ranges::Shifts);
    let (_home, store) = store();
    leave(&store, &TEXT[..10]);
    let model = artifact(server.up().await);
    let refused = fetch(&store, &model).await;
    assert!(matches!(
        refused,
        Err(FetchError::Refused(StatusCode::PARTIAL_CONTENT))
    ));
    assert!(!store.has(&[model]));
}

#[tokio::test]
async fn a_whole_file_left_unnamed_needs_no_server() {
    let (_home, store) = store();
    leave(&store, TEXT);
    let model = artifact("http://127.0.0.1:1/".to_owned());
    fetch(&store, &model).await.unwrap();
    assert!(store.has(&[model]));
}

#[tokio::test]
async fn another_file_of_the_same_length_is_deleted() {
    let other: &'static [u8] = b"the weights of a very other model";
    assert_eq!(other.len(), TEXT.len());
    let (_home, store) = store();
    let model = artifact(Server::of(other, Ranges::Honours).up().await);
    let changed = fetch(&store, &model).await;
    assert!(matches!(changed, Err(FetchError::Changed(name)) if name == "model.bin"));
    assert!(!left(&store) && !store.has(&[model]));
}

#[tokio::test]
async fn a_file_that_is_too_long_is_deleted() {
    let longer: &'static [u8] = b"the weights of a very small model, and then some";
    let (_home, store) = store();
    let model = artifact(Server::of(longer, Ranges::Honours).up().await);
    let changed = fetch(&store, &model).await;
    assert!(matches!(changed, Err(FetchError::Changed(_))));
    assert!(!left(&store));
}

#[tokio::test]
async fn one_that_ends_early_is_kept_for_the_next_try() {
    let (_home, store) = store();
    let model = artifact(Server::of(&TEXT[..10], Ranges::Honours).up().await);
    let short = fetch(&store, &model).await;
    assert!(matches!(short, Err(FetchError::Network(_))));
    assert!(left(&store) && !store.has(&[model]));
}

#[tokio::test]
async fn a_server_that_refuses_or_is_not_there_is_told_apart() {
    let (_home, store) = store();
    let mut gone = Server::of(b"no", Ranges::Honours);
    gone.status = StatusCode::NOT_FOUND;
    let refused = fetch(&store, &artifact(gone.up().await)).await;
    assert!(matches!(
        refused,
        Err(FetchError::Refused(StatusCode::NOT_FOUND))
    ));
    let nobody = fetch(&store, &artifact("http://127.0.0.1:1/".to_owned())).await;
    assert!(matches!(nobody, Err(FetchError::Network(why)) if !why.contains("127.0.0.1:1/")));
}

#[tokio::test]
async fn a_second_terminal_waits_and_then_finds_the_file() {
    let server = Server::of(TEXT, Ranges::Honours);
    let (_home, store) = store();
    let model = artifact(server.up().await);
    std::fs::create_dir_all(&store.dir).unwrap();
    let first = store.lock(".lock").await.unwrap();
    let second = {
        let (store, model) = (store.clone(), model.clone());
        tokio::spawn(async move { fetch(&store, &model).await })
    };
    tokio::time::sleep(LOOK_AGAIN / 2).await;
    assert!(!second.is_finished());
    // The first one put it there.
    std::fs::write(store.path(&model), TEXT).unwrap();
    drop(first);
    second.await.unwrap().unwrap();
    assert_eq!(server.asked(), []);
}

#[test]
fn progress_is_whole_only_at_the_end() {
    let progress = Progress::default();
    assert_eq!(progress.percent(1000), 0);
    progress.set(999);
    assert_eq!(progress.percent(1000), 99);
    progress.set(1000);
    assert_eq!(progress.percent(1000), 100);
    assert_eq!(progress.percent(0), 100);
}

#[tokio::test]
async fn an_archive_is_unpacked_to_its_folder_and_not_kept() {
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(4);
    header.set_mode(0o755);
    archive
        .append_data(&mut header, "program/bin/run", &b"code"[..])
        .unwrap();
    let packed = archive.into_inner().unwrap().finish().unwrap();
    let packed: &'static [u8] = packed.leak();
    let artifact = Artifact {
        name: "program".to_owned(),
        url: Server::of(packed, Ranges::Honours).up().await,
        bytes: packed.len() as u64,
        sha256: hex(&Sha256::digest(packed)),
        archive: true,
    };
    let dir = TempDir::new().unwrap();
    // What an earlier try that was cut off left behind.
    std::fs::create_dir_all(dir.path().join("program.unpacked/program/old")).unwrap();
    let store = Store::new(dir.path().to_owned());
    assert!(!store.has(std::slice::from_ref(&artifact)));
    store
        .fetch(
            &Client::new(),
            std::slice::from_ref(&artifact),
            &Progress::default(),
        )
        .await
        .unwrap();
    assert!(store.has(std::slice::from_ref(&artifact)));
    let run = dir.path().join("program/bin/run");
    assert_eq!(std::fs::read(&run).unwrap(), b"code");
    let mode = std::os::unix::fs::PermissionsExt::mode(&run.metadata().unwrap().permissions());
    assert_eq!(mode & 0o100, 0o100);
    let mut left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, [".lock", "program"]);
}

#[tokio::test]
async fn removing_gives_back_everything_unless_a_download_runs() {
    let dir = TempDir::new().unwrap();
    let store = Store::new(dir.path().join("voice"));
    assert_eq!(store.remove().unwrap(), 0, "nothing was fetched");

    std::fs::create_dir_all(dir.path().join("voice/program/bin")).unwrap();
    std::fs::write(dir.path().join("voice/model"), "12345").unwrap();
    std::fs::write(dir.path().join("voice/program/bin/run"), "123").unwrap();
    let running = store.lock(".lock").await.unwrap();
    assert_eq!(
        store.remove().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(running);
    assert_eq!(store.remove().unwrap(), 8);
    assert!(!dir.path().join("voice").exists());
}

#[tokio::test]
async fn removing_waits_for_a_helper_that_ends_and_refuses_while_one_stays() {
    let dir = TempDir::new().unwrap();
    let store = Store::new(dir.path().to_owned());
    drop(store.lock(".lock").await.unwrap());
    std::fs::write(dir.path().join("model"), "12345").unwrap();
    let helper = store.lock(IN_USE).await.unwrap();
    assert_eq!(
        store.remove().unwrap_err().kind(),
        io::ErrorKind::ResourceBusy
    );
    assert!(dir.path().join("model").exists());
    let ending = std::thread::spawn(move || {
        std::thread::sleep(LOOK_AGAIN);
        drop(helper);
    });
    assert_eq!(store.remove().unwrap(), 5);
    ending.join().unwrap();
}
