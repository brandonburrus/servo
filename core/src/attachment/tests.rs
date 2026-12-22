use super::*;

#[test]
fn a_kind_names_the_config_input_it_requires() {
    for image in [Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Webp] {
        assert_eq!(super::part(image), Part::Image);
    }
    assert_eq!(super::part(Kind::Pdf), Part::Pdf);
    for audio in [Kind::Wav, Kind::Mp3] {
        assert_eq!(super::part(audio), Part::Audio);
    }
}
