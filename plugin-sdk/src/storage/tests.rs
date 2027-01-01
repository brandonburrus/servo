use super::*;

#[test]
fn a_size_reads_in_the_largest_unit_it_fills() {
    for (bytes, read) in [
        (0, "0 B"),
        (1000, "1000 B"),
        (1024, "1.0 KiB"),
        (9 * 1024 * 1024 + 900 * 1024, "9.9 MiB"),
        (380 << 20, "380 MiB"),
        ((1 << 30) - 1, "1.0 GiB"),
        (16 << 30, "16 GiB"),
        (3000 << 40, "3000 TiB"),
    ] {
        assert_eq!(readable_size(bytes), read, "{bytes}");
    }
}
