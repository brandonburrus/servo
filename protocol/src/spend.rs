//! Costs and counts as text.

/// Units of [`Spend::cost`] in a US dollar.
///
/// A price is micro-USD per million tokens, so tokens times price is a whole number
/// of trillionths of a dollar, and adding those up is exact where adding dollars as
/// floats drifts.
pub const COST_UNITS_PER_USD: f64 = 1.0e12;

/// A count with a comma between each group of three digits.
#[must_use]
pub fn format_count(count: impl Into<u128>) -> String {
    group_digits(&count.into().to_string())
}

/// A USD amount as every usage and budget surface shows it: four places under a
/// dollar, two from a dollar up, with thousands separators in the whole part.
///
/// A request costs fractions of a cent, which two places would show as `$0.00` and
/// so as free; from a dollar up the cents are the whole of what is worth reading.
#[must_use]
pub fn format_usd(usd: f64) -> String {
    let places = if usd < 1.0 { 4 } else { 2 };
    let text = format!("{usd:.places$}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    format!("${}.{fraction}", group_digits(whole))
}

fn group_digits(digits: &str) -> String {
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}
