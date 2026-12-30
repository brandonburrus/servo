use super::*;

#[test]
fn sockets_are_read_with_their_whole_name() {
    let listed = "Num       RefCount Protocol Flags    Type St Inode Path\n\
        0000000000000000: 00000002 00000000 00010000 0001 01 1234 /home/me/a b.sock\n\
        0000000000000000: 00000003 00000000 00000000 0001 03 1235\n\
        0000000000000000: 00000002 00000000 00010000 0001 01 1236 @/tmp/.X11-unix/X0\n\
        0000000000000000: 00000003 00000000 00000000 0001 03 1237 /home/me/a b.sock\n";
    assert_eq!(sockets_in(listed), [PathBuf::from("/home/me/a b.sock")]);
}
