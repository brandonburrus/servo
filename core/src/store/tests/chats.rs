use std::os::unix::fs::{PermissionsExt as _, symlink};

use super::*;

/// A chat that was started, with a file in its folder, and closed again.
fn chat(store: &SessionStore) -> (SessionId, PathBuf) {
    let chat = store.new_chat().expect("a folder");
    let folder = chat.folder().to_path_buf();
    let open = store
        .create_chat(chat, new_session("/elsewhere"), false)
        .expect("a session");
    let id = open.meta().id;
    assert!(open.meta().chat);
    let cwd = folder.to_str().expect("UTF-8");
    assert_eq!(open.meta().cwd, cwd);
    let mut first = created(&id, cwd);
    if let EventPayload::SessionCreated { chat, .. } = &mut first.payload {
        *chat = true;
    }
    append(open.dir(), &jsonl(&[first]));
    fs::write(folder.join("note"), "hello").expect("a file");
    (id, folder)
}

fn is_listed_as_chat(store: &SessionStore, id: &SessionId) -> bool {
    let open = store.open(id).expect("it opens");
    open.meta().chat
}

#[test]
fn a_chat_has_a_folder_of_its_own_until_it_is_deleted() {
    let (home, store) = store();
    let (id, folder) = chat(&store);
    assert_eq!(folder, chats_folder(home.path()).join(id.as_str()));
    let mode = fs::metadata(&folder)
        .expect("a folder")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(is_listed_as_chat(&store, &id));
    assert!(is_in_chats(home.path(), &folder));
    assert!(is_in_chats(home.path(), &chats_folder(home.path())));
    assert!(!is_in_chats(home.path(), home.path()));
    assert!(store.chat_space(&id).expect("measured") > 0);

    let locked = store.lock_only(&id).expect("nobody has it");
    store.remove(locked).expect("removed");
    assert!(!folder.exists());
}

#[test]
fn a_chat_that_was_not_started_leaves_no_folder() {
    let (_home, store) = store();
    let folder = {
        let chat = store.new_chat().expect("a folder");
        assert!(chat.folder().is_dir());
        chat.folder().to_path_buf()
    };
    assert!(!folder.exists());
}

#[test]
fn a_chat_that_was_moved_is_none() {
    let (home, store) = store();
    let (id, _) = chat(&store);
    let open = store.open(&id).expect("it opens");
    let to = home.path().display().to_string();
    store.record_move(open, &to).expect("moved");
    assert!(!is_listed_as_chat(&store, &id));
}

#[test]
fn the_files_of_a_chat_are_copied_and_no_link_is_followed() {
    let (home, store) = store();
    let (_, folder) = chat(&store);
    let secret = home.path().join("secret");
    fs::write(&secret, "secret").expect("a file");
    symlink(&secret, folder.join("link")).expect("a link");
    fs::create_dir(folder.join("bin")).expect("a folder");
    let script = folder.join("bin/run");
    fs::write(&script, "#!/bin/sh").expect("a file");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("executable");
    nix::unistd::mkfifo(&folder.join("pipe"), nix::sys::stat::Mode::S_IRUSR).expect("a pipe");

    let fork = crate::id::new_session_id();
    let copy = store.fork_chat(&fork, &folder).expect("copied");
    assert_eq!(copy, folder.with_file_name(fork.as_str()));
    assert_eq!(
        fs::read_to_string(copy.join("note")).expect("a copy"),
        "hello"
    );
    assert_eq!(fs::read_link(copy.join("link")).expect("a link"), secret);
    let mode = fs::metadata(copy.join("bin/run"))
        .expect("a copy")
        .permissions();
    assert_eq!(mode.mode() & 0o777, 0o755);
    assert!(!copy.join("pipe").exists());
}
