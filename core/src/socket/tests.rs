use std::os::unix::net::UnixListener as StdListener;

use super::*;

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .expect("it is there")
        .permissions()
        .mode()
        & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("set the mode");
}

#[tokio::test]
async fn a_socket_and_the_folder_made_for_it_are_the_owners_alone() {
    let home = tempfile::tempdir().expect("temp dir");
    let socket = home.path().join("run").join("host.sock");

    let _listener = bind_private(&socket).expect("bound");

    assert_eq!(mode(&socket), 0o600);
    assert_eq!(mode(socket.parent().expect("a folder")), 0o700);
    tokio::net::UnixStream::connect(&socket)
        .await
        .expect("it is served");
}

#[tokio::test]
async fn a_folder_others_can_read_is_refused_and_left_as_it_was() {
    let home = tempfile::tempdir().expect("temp dir");
    let shared = home.path().join("shared");
    std::fs::create_dir(&shared).expect("create");
    set_mode(&shared, 0o744);
    let socket = shared.join("host.sock");
    std::fs::write(&socket, "someone else's").expect("write");

    let refused = bind_private(&socket).expect_err("others can look in");

    assert!(matches!(refused, BindError::NotPrivate(_)), "{refused:?}");
    assert_eq!(
        std::fs::read_to_string(&socket).expect("still there"),
        "someone else's"
    );
}

#[tokio::test]
async fn a_socket_a_dead_process_left_is_replaced() {
    let home = tempfile::tempdir().expect("temp dir");
    let folder = home.path().join("run");
    crate::store::create_dir_private(&folder).expect("create");
    let socket = folder.join("host.sock");
    drop(StdListener::bind(&socket).expect("the first owner"));
    assert!(socket.exists(), "closing a socket leaves its file");

    let _listener = bind_private(&socket).expect("bound over it");

    tokio::net::UnixStream::connect(&socket)
        .await
        .expect("it is served");
}

#[tokio::test]
async fn a_folder_that_cannot_be_made_is_the_step_that_failed() {
    let home = tempfile::tempdir().expect("temp dir");
    let file = home.path().join("file");
    std::fs::write(&file, b"").expect("write");

    let refused = bind_private(&file.join("run").join("host.sock")).expect_err("under a file");

    assert!(matches!(refused, BindError::Folder(_)), "{refused:?}");
}

#[tokio::test]
async fn a_path_too_long_for_a_socket_is_the_step_that_failed() {
    let home = tempfile::tempdir().expect("temp dir");
    let socket = home.path().join("run").join("x".repeat(120));

    let refused = bind_private(&socket).expect_err("the kernel has no room for it");

    assert!(matches!(refused, BindError::Bind(_)), "{refused:?}");
}

#[tokio::test]
async fn both_ends_of_our_own_connection_are_the_same_user() {
    let home = tempfile::tempdir().expect("temp dir");
    let socket = home.path().join("run").join("host.sock");
    let listener = bind_private(&socket).expect("bound");
    let client = tokio::net::UnixStream::connect(&socket)
        .await
        .expect("connect");
    let (server, _) = listener.accept().await.expect("accept");

    assert!(same_user(&client).expect("the peer's user"));
    assert!(same_user(&server).expect("the peer's user"));
}

#[test]
fn a_socket_directory_without_a_usable_home_falls_back_to_tmp() {
    use std::os::unix::ffi::OsStringExt as _;

    let uid = uid();
    let fallback = PathBuf::from("/tmp").join(format!("servo-{uid}"));
    assert_eq!(socket_dir_from(None, None), fallback);
    let non_utf8 = std::ffi::OsString::from_vec(vec![0xff]);
    assert_eq!(socket_dir_from(Some(&non_utf8), None), fallback);
    assert_eq!(socket_dir_from(None, Some(&non_utf8)), fallback);
    let home = std::ffi::OsStr::new("/home/me");
    assert_eq!(
        socket_dir_from(None, Some(home)),
        PathBuf::from("/home/me/.servo/run").join(format!("servo-{uid}"))
    );
    let servo_home = std::ffi::OsStr::new("/var/servo");
    assert_eq!(
        socket_dir_from(Some(servo_home), Some(home)),
        PathBuf::from("/var/servo/run").join(format!("servo-{uid}"))
    );
}

/// A runtime directory anyone else can write to is one whose socket could be
/// swapped out under the shims, so it is refused before anything is bound.
#[test]
fn a_runtime_directory_shared_with_anyone_else_is_refused() {
    let home = tempfile::tempdir().expect("temp dir");
    let private = home.path().join("private");
    std::fs::create_dir(&private).expect("create");
    set_mode(&private, 0o700);
    check_private_dir(&private).expect("only this user can reach it");

    let shared = home.path().join("shared");
    std::fs::create_dir(&shared).expect("create");
    set_mode(&shared, 0o777);
    let refused = check_private_dir(&shared).expect_err("anyone can replace the socket");
    assert!(
        refused.to_string().contains("its mode is 777"),
        "the reason names what is wrong: {refused}"
    );

    let file = home.path().join("file");
    std::fs::write(&file, b"").expect("write");
    let refused = check_private_dir(&file).expect_err("a file is not a directory");
    assert!(refused.to_string().contains("not a directory"), "{refused}");
}
