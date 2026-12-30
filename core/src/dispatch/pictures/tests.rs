use super::*;

fn png(name: &str) -> Attachment {
    Attachment::new(name, b"\x89PNG\r\n\x1a\n....".to_vec())
}

#[test]
fn a_call_takes_four_pictures_in_their_order_and_no_other_file() {
    let pictures = Pictures::default();
    pictures.open(None);
    for name in ["a.png", "b.png", "c.png", "d.png"] {
        pictures.picture(png(name)).expect("there is room");
    }
    let fifth = pictures.picture(png("e.png")).expect_err("there is none");
    assert!(fifth.message().contains("at most 4 pictures"), "{fifth}");

    let taken = pictures.finish();
    let names: Vec<_> = taken.iter().map(Attachment::name).collect();
    assert_eq!(names, ["a.png", "b.png", "c.png", "d.png"]);

    pictures.open(None);
    let pdf = Attachment::new("a.png", b"%PDF-1.7".to_vec());
    let refused = pictures.picture(pdf).expect_err("it is a PDF");
    assert!(refused.message().contains("is not a PNG"), "{refused}");
}

#[test]
fn none_is_taken_outside_a_call_after_it_or_for_a_model_that_cannot_see() {
    let pictures = Pictures::default();
    let error = pictures.picture(png("a.png")).expect_err("no call runs");
    assert!(error.message().contains("not in a job"), "{error}");

    pictures.open(Some("model m takes no image input".to_owned()));
    let error = pictures.picture(png("a.png")).expect_err("it cannot see");
    assert_eq!(error.message(), "model m takes no image input");

    pictures.open(None);
    pictures.picture(png("a.png")).expect("there is room");
    pictures.run_again();
    assert!(
        pictures.finish().is_empty(),
        "the second run brings its own"
    );
    let error = pictures.picture(png("a.png")).expect_err("it has ended");
    assert!(error.message().contains("has ended"), "{error}");
}
