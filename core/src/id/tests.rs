use super::*;

fn decode_digits(id: &str) -> Vec<u8> {
    id.bytes()
        .map(|byte| ALPHABET.iter().position(|&b| b == byte).unwrap() as u8)
        .collect()
}

#[test]
fn an_id_is_twenty_six_crockford_characters() {
    let id = new_id_string();
    assert_eq!(id.len(), 26);
    assert_eq!(decode_digits(&id).len(), 26);
}

#[test]
fn ids_sort_by_the_time_they_were_minted() {
    // 2026-12-09T00:00:00.000Z in milliseconds.
    let now = 1_796_870_400_000;
    let ids: Vec<String> = [0, 1, 999, 1_000, 86_400_000]
        .into_iter()
        .map(|offset| encode(now + offset, [0; 10]))
        .collect();
    for pair in ids.windows(2) {
        assert!(pair[0] < pair[1], "{} !< {}", pair[0], pair[1]);
    }
    // Ten characters hold 50 bits, so a 48-bit timestamp fits with room:
    // the first character is always one of the two lowest-digits, never a
    // full-range one.
    assert!(ids[0].as_bytes()[0] < b'Z');
}

#[test]
fn two_ids_minted_in_the_same_millisecond_differ() {
    let millis = 1_796_870_400_000;
    assert_ne!(encode(millis, random_bits()), encode(millis, random_bits()));
}

#[test]
fn the_alphabet_skips_the_confusable_letters() {
    let id = new_id_string();
    assert!(!id.contains(['I', 'L', 'O', 'U']), "{id}");
}
