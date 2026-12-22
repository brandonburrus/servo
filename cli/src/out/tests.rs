use super::*;

struct Failing;

impl Write for Failing {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::StorageFull, "no space"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn text_and_line_write_without_forcing_a_trailing_newline() {
    let mut out = Out::new(Vec::new());
    out.text("first").expect("written");
    out.line("second").expect("written");
    assert_eq!(out.inner, b"firstsecond\n");
    assert!(!out.is_closed());
}

#[test]
fn a_closed_pipe_ends_output_quietly_and_stays_closed() {
    let (reader, writer) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
    drop(reader);
    let mut out = Out::new(writer);
    out.line("first").expect("a closed pipe is not an error");
    assert!(out.is_closed());
    out.text("anything else")
        .expect("further output is skipped");
    out.line("more").expect("further output is skipped");
    assert!(out.is_closed());
    write!(out, "through the Write impl").expect("a closed pipe is not an error");
    out.flush().expect("a closed pipe is not an error");
}

#[test]
fn another_write_failure_is_reported_with_a_hint() {
    let mut out = Out::new(Failing);
    let error = out.line("first").expect_err("a full disk is an error");
    assert!(error.message().contains("the output could not be written"));
    assert!(
        error
            .message()
            .contains("redirect stdout to a file or pipe")
    );
    assert!(!out.is_closed());
}
