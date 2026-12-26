// Values in method strings: docs/freearc/entropy.md section 2.

// A decimal number and nothing else.
pub(super) fn integer(text: &str) -> Option<u32> {
    let text = text.strip_prefix('=').unwrap_or(text);
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

// A size in bytes; without a unit the number is a power of two.
pub(super) fn size(text: &str) -> Option<u64> {
    let text = text.strip_prefix('=').unwrap_or(text);
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (number, unit) = text.split_at(digits);
    let number: u64 = number.parse().ok()?;
    let shift = match unit.bytes().next() {
        Some(b'b') => 0,
        Some(b'k') => 10,
        Some(b'm') => 20,
        Some(b'g') => 30,
        Some(b'^') | None => return 1u64.checked_shl(u32::try_from(number).ok()?),
        Some(_) => return None,
    };
    number.checked_mul(1 << shift)
}

// The value of a parameter that is a size with a unit and nothing else, as
// opposed to a number or a percentage.
pub(super) fn bare_size(text: &str) -> Option<u64> {
    let unit = text.trim_start_matches(|c: char| c.is_ascii_digit());
    (unit.len() < text.len() && unit.starts_with(['b', 'k', 'm', 'g', '^']))
        .then(|| size(text))
        .flatten()
}
