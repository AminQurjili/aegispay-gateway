//! Secret-redacting wrappers and pure-Rust Luhn validation helpers.

use std::fmt;

/// Wrapper that prevents accidental secret exposure in logs (`Debug`) and formatted strings (`Display`).
///
/// Intentionally does **not** implement `serde::Serialize` so structs holding secrets cannot
/// accidentally serialize raw credentials into JSON responses or outbox payloads.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Redacted<T>(T);

impl<T> Redacted<T> {
    /// Wraps a sensitive value so its `Debug` and `Display` output is always `"[REDACTED]"`.
    #[must_use]
    pub const fn new(inner: T) -> Self {
        Self(inner)
    }

    /// Explicitly borrows the inner secret for authorized cryptographic or HTTP header use.
    #[must_use]
    pub const fn expose(&self) -> &T {
        &self.0
    }

    /// Consumes the wrapper and returns the inner secret.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Redacted<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl<T> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Validates an ASCII digit string using the ISO/IEC 7812 Luhn checksum algorithm.
///
/// Returns `false` if `digits` is shorter than 2 characters or contains any non-ASCII-digit byte.
#[must_use]
pub fn validate_luhn(digits: &str) -> bool {
    if digits.len() < 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }

    let sum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(idx, b)| {
            let digit = u32::from(b - b'0');
            if idx % 2 == 1 {
                let doubled = digit * 2;
                if doubled > 9 { doubled - 9 } else { doubled }
            } else {
                digit
            }
        })
        .sum();

    sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tc05_redacted_never_leaks_secret_in_debug_or_display() {
        let secret = Redacted::new("sk_test_12345");
        let debug_out = format!("{secret:?}");
        let display_out = format!("{secret}");

        assert_eq!(debug_out, "[REDACTED]");
        assert_eq!(display_out, "[REDACTED]");
        assert!(!debug_out.contains("sk_test_12345"));
        assert!(!display_out.contains("sk_test_12345"));
        assert_eq!(*secret.expose(), "sk_test_12345");
    }

    #[test]
    fn validate_luhn_checks_magic_cards_and_rejects_invalid_inputs() {
        let valid_cards = [
            "4242424242424242",
            "4000000000000119",
            "4000000000000002",
            "4000000000000341",
            "4000002760003184",
            "4000000000009995",
            "79927398713",
        ];
        for pan in valid_cards {
            assert!(validate_luhn(pan), "expected Luhn-valid PAN: {pan}");
        }

        let invalid_inputs = [
            "",
            "0",
            "4242424242424243",
            "4000000000000110",
            "4000000000003184",
            "4242-4242-4242-4242",
            "4242abcd42424242",
        ];
        for bad in invalid_inputs {
            assert!(!validate_luhn(bad), "expected Luhn-invalid input: {bad}");
        }
    }
}
