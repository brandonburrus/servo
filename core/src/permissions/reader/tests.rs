use super::*;

const SMALL: usize = 1024 * 1024;

#[test]
fn a_job_that_panics_is_an_answer_and_the_thread_goes_on() {
    let mut reader = Reader::new(SMALL, Duration::from_secs(10));
    let failed: Result<(), _> = reader.run(|| panic!("the parser broke"));
    assert_eq!(failed, Err("reading it failed"));
    assert_eq!(reader.run(|| 7), Ok(7));
}

#[test]
fn a_job_that_takes_too_long_holds_up_the_rest_until_it_ends() {
    let mut reader = Reader::new(SMALL, Duration::from_millis(50));
    let (finish, finished) = channel::<()>();
    let slow = reader.run(move || {
        let _ = finished.recv();
    });
    assert_eq!(slow, Err("it takes too long to read"));
    assert_eq!(reader.run(|| 7), Err("an earlier line is still being read"));

    drop(finish);
    let started = std::time::Instant::now();
    while reader.run(|| 7) != Ok(7) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "it never ended"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_thread_that_cannot_be_made_is_an_answer() {
    let mut reader = Reader::new(1 << 60, Duration::from_secs(10));
    assert_eq!(reader.run(|| 7), Err("there is no room to read it"));
}

#[test]
fn a_thread_that_was_let_go_is_made_again() {
    let mut reader = Reader::new(SMALL, Duration::from_secs(10));
    let on = |reader: &mut Reader| reader.run(|| std::thread::current().id()).expect("an id");
    let first = on(&mut reader);
    assert_eq!(on(&mut reader), first);
    reader.end();
    assert_ne!(on(&mut reader), first);
}
