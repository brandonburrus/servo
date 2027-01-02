use std::io::Cursor;
use std::sync::Arc;

use servo_agent_plugin_sdk::PictureRegion;

use super::*;

fn png(name: &str) -> Picture {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(4, 2)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("it encodes");
    Picture::new(name, bytes.into_inner())
}

async fn one(pictures: &Pictures, picture: Picture) -> Result<ShownPicture> {
    pictures.pictures(vec![picture]).await.remove(0)
}

async fn refused(pictures: &Pictures) -> String {
    let error = one(pictures, png("a.png"))
        .await
        .expect_err("none is taken");
    error.message().to_owned()
}

#[tokio::test]
async fn a_call_takes_four_pictures_in_their_order_and_says_which_is_which() {
    let pictures = Pictures::default();
    pictures.open(None, None);
    assert_eq!(pictures.refusal(), None);
    let pdf = Picture::new("x.png", b"%PDF-1.7".to_vec());
    let names = ["a.png", "b.png", "c.png", "d.png", "e.png"];
    let mut sent: Vec<_> = names.map(png).into();
    sent.insert(1, pdf);
    sent[2].region = Some(PictureRegion::new(1, 0, 1, 1));

    let shown = pictures.pictures(sent).await;

    let told: Vec<_> = shown
        .iter()
        .map(|shown| shown.as_ref().map(|shown| (shown.number, shown.shown)))
        .collect();
    assert_eq!(told[0], Ok((1, (4, 2))));
    let not = |index: usize| told[index].expect_err("it is not shown").message();
    assert!(not(1).contains("is not a PNG"), "{}", not(1));
    assert_eq!(told[2], Ok((2, (1, 1))), "what is refused takes no place");
    assert_eq!(told[4], Ok((4, (4, 2))));
    assert!(not(5).contains("at most 4 pictures"), "{}", not(5));

    let (taken, _) = pictures.finish();
    let taken: Vec<_> = taken.iter().map(Attachment::name).collect();
    assert_eq!(taken, names[..4]);
}

#[tokio::test]
async fn commands_that_run_at_once_share_the_places() {
    let pictures = Arc::new(Pictures::default());
    pictures.open(None, None);
    let looking = (0..6).map(|_| {
        let pictures = Arc::clone(&pictures);
        tokio::spawn(async move { one(&pictures, png("a.png")).await })
    });
    let mut numbers = Vec::new();
    for look in looking.collect::<Vec<_>>() {
        numbers.extend(look.await.expect("it ran").ok().map(|shown| shown.number));
    }
    numbers.sort_unstable();
    assert_eq!(numbers, [1, 2, 3, 4]);
}

#[tokio::test]
async fn none_is_taken_outside_a_call_after_it_or_for_a_model_that_cannot_see() {
    let pictures = Pictures::default();
    assert!(refused(&pictures).await.contains("not in a job"));

    pictures.open(Some("model m takes no image input".to_owned()), None);
    assert_eq!(refused(&pictures).await, "model m takes no image input");
    assert_eq!(
        pictures.refusal().as_deref(),
        Some("model m takes no image input")
    );

    pictures.open(None, None);
    one(&pictures, png("a.png")).await.expect("there is room");
    pictures.run_again();
    assert!(
        pictures.finish().0.is_empty(),
        "the second run brings its own"
    );
    assert!(refused(&pictures).await.contains("has ended"));
}

/// One that fails takes no place, but as long as one that is shown.
#[tokio::test]
async fn a_call_tries_only_so_many() {
    let pictures = Pictures::default();
    pictures.open(None, None);
    let broken = Picture::new("a.png", png("a.png").bytes[..40].to_vec());
    let shown = pictures.pictures(vec![broken; MOST_TRIED]).await;
    assert!(shown.iter().all(Result::is_err));
    assert!(refused(&pictures).await.contains("in another call"));
    assert!(pictures.refusal().is_some());
}

fn to_show(name: &str, width: u32, height: u32) -> PictureToShow {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("it encodes");
    PictureToShow::new(name, bytes.into_inner())
}

#[tokio::test]
async fn the_user_gets_the_file_as_it_is_also_when_the_model_cannot_see() {
    let pictures = Pictures::default();
    pictures.open(Some("model m takes no image input".to_owned()), None);
    assert_eq!(pictures.show_refusal(), None);
    let large = to_show("a.png", 3000, 2).with_caption(Some("Wide".to_owned()));
    let broken = PictureToShow::new("b.png", large.bytes[..40].to_vec());

    let shown = pictures.show(vec![large.clone(), broken], false).await;

    assert_eq!(shown.pictures[0].as_ref().ok(), Some(&(3000, 2)));
    assert!(shown.pictures[1].is_err(), "{shown:?}");
    let (seen, shown) = pictures.finish();
    assert!(seen.is_empty());
    let [
        ToUser {
            pictures: kept,
            compare: false,
        },
    ] = &shown[..]
    else {
        panic!("one command showed something: {shown:?}");
    };
    let [one] = &kept[..] else {
        panic!("one picture is whole: {kept:?}");
    };
    assert_eq!(one.picture, large);
    assert_eq!((one.media_type, one.size), ("image/png", (3000, 2)));
}

#[tokio::test]
async fn the_commands_of_a_call_show_the_user_four_pictures_together() {
    let pictures = Pictures::default();
    pictures.open(None, None);
    let three = vec![to_show("a.png", 4, 2); 3];
    let first = pictures.show(three.clone(), false).await;
    assert!(first.pictures.iter().all(Result::is_ok));
    let second = pictures.show(three, false).await;
    assert!(second.pictures[0].is_ok());
    for none in &second.pictures[1..] {
        let error = none.as_ref().expect_err("there is no room").message();
        assert_eq!(
            error,
            "one call can show 4 pictures; show the others in another call"
        );
    }
    assert!(pictures.show_refusal().is_some());
    assert_eq!(pictures.refusal(), None, "the model can still look at some");
    let counts: Vec<_> = pictures.finish().1.iter().map(Counted::count).collect();
    assert_eq!(counts, [3, 1]);
}

#[tokio::test]
async fn two_pictures_can_be_compared_when_they_have_the_same_proportions() {
    for (size, other, is_compared) in [
        ((40, 20), (40, 20), true),
        ((40, 20), (80, 40), true),
        // A half of a pixel is rounded.
        ((1001, 501), (2002, 1001), true),
        ((40, 20), (40, 22), false),
        ((40, 20), (20, 40), false),
    ] {
        let pictures = Pictures::default();
        pictures.open(None, None);
        let pair = vec![
            to_show("a.png", size.0, size.1),
            to_show("b.png", other.0, other.1),
        ];
        let shown = pictures.show(pair, true).await;
        assert_eq!(shown.compared, is_compared, "{size:?} {other:?}");
        assert_eq!(pictures.finish().1[0].compare, is_compared);
    }
}

#[tokio::test]
async fn an_agent_and_a_job_show_the_user_nothing() {
    let pictures = Pictures::default();
    let why = pictures.show_refusal().expect("no call is open");
    assert!(why.contains("not in a job"), "{why}");
    pictures.open(None, Some("only the session".to_owned()));
    let shown = pictures.show(vec![to_show("a.png", 1, 1)], false).await;
    let error = shown.pictures[0].as_ref().expect_err("it is refused");
    assert_eq!(error.message(), "only the session");
    assert!(pictures.finish().1.is_empty());
}
