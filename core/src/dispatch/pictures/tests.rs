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
    pictures.open(None);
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

    let taken = pictures.finish();
    let taken: Vec<_> = taken.iter().map(Attachment::name).collect();
    assert_eq!(taken, names[..4]);
}

#[tokio::test]
async fn commands_that_run_at_once_share_the_places() {
    let pictures = Arc::new(Pictures::default());
    pictures.open(None);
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

    pictures.open(Some("model m takes no image input".to_owned()));
    assert_eq!(refused(&pictures).await, "model m takes no image input");
    assert_eq!(
        pictures.refusal().as_deref(),
        Some("model m takes no image input")
    );

    pictures.open(None);
    one(&pictures, png("a.png")).await.expect("there is room");
    pictures.run_again();
    assert!(
        pictures.finish().is_empty(),
        "the second run brings its own"
    );
    assert!(refused(&pictures).await.contains("has ended"));
}

/// One that fails takes no place, but as long as one that is shown.
#[tokio::test]
async fn a_call_tries_only_so_many() {
    let pictures = Pictures::default();
    pictures.open(None);
    let broken = Picture::new("a.png", png("a.png").bytes[..40].to_vec());
    let shown = pictures.pictures(vec![broken; MOST_TRIED]).await;
    assert!(shown.iter().all(Result::is_err));
    assert!(refused(&pictures).await.contains("in another call"));
    assert!(pictures.refusal().is_some());
}
