//! Strict arithmetic expression evaluator (requirement 3, plan §3 rule 4).
//!
//! Accepted grammar is delegated to `meval` (`+ - * / ^ ( )`, f64) after
//! rewriting `**` to `^`. On top of that we enforce:
//! - only ASCII digits, operators, parentheses, `.` and whitespace;
//! - at least one operator character (`+ - * / ^`);
//! - the whole (trimmed) string must parse;
//! - the result must be a finite `f64` (no NaN / ±inf);
//! - a length cap of [`MAX_EXPR_LEN`] characters (plan §8 risk table).

/// Maximum accepted expression length in characters (after trimming).
pub const MAX_EXPR_LEN: usize = 256;

/// Why an input was not treated as a calculation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprError {
    /// Input is empty or whitespace only.
    Empty,
    /// Input exceeds [`MAX_EXPR_LEN`] characters.
    TooLong,
    /// Input contains a character outside the calculator alphabet.
    InvalidChars,
    /// Input has no operator character (`+ - * / ^`).
    NoOperator,
    /// `meval` could not parse the whole string.
    Parse,
    /// The result is NaN or infinite (division by zero, overflow, ...).
    NotFinite,
}

/// Rewrites `**` to `^`, leaving every other character untouched.
fn normalize_power(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '*' && chars.peek() == Some(&'*') {
            chars.next();
            out.push('^');
        } else {
            out.push(c);
        }
    }
    out
}

/// Evaluates `input` as an arithmetic expression, returning a descriptive
/// error when it is not accepted as a calculation.
pub fn try_evaluate(input: &str) -> Result<f64, ExprError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(ExprError::Empty);
    }
    if trimmed.chars().count() > MAX_EXPR_LEN {
        return Err(ExprError::TooLong);
    }
    if !trimmed.chars().all(|c| {
        c.is_ascii_digit()
            || matches!(c, '+' | '-' | '*' | '/' | '^' | '(' | ')' | '.')
            || c.is_whitespace()
    }) {
        return Err(ExprError::InvalidChars);
    }
    if !trimmed
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '^'))
    {
        return Err(ExprError::NoOperator);
    }
    let normalized = normalize_power(trimmed);
    let value = meval::eval_str(&normalized).map_err(|_| ExprError::Parse)?;
    if !value.is_finite() {
        return Err(ExprError::NotFinite);
    }
    Ok(value)
}

/// Convenience wrapper: `Some(value)` when `input` is a valid calculation.
pub fn evaluate(input: &str) -> Option<f64> {
    try_evaluate(input).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_power_rewrites_double_star_only() {
        assert_eq!(normalize_power("(1+2)**3"), "(1+2)^3");
        assert_eq!(normalize_power("2*3"), "2*3");
        assert_eq!(normalize_power("2***3"), "2^*3");
    }

    #[test]
    fn whitespace_and_unary_minus_are_accepted() {
        assert_eq!(evaluate("  2 + 3 * 4  "), Some(14.0));
        assert_eq!(evaluate("-2.5 / 2"), Some(-1.25));
        assert_eq!(evaluate("2 ^ 10"), Some(1024.0));
    }

    #[test]
    fn empty_input_is_rejected() {
        assert_eq!(try_evaluate("   "), Err(ExprError::Empty));
    }

    #[test]
    fn length_cap_is_enforced() {
        let long = format!("1+{}", "1".repeat(MAX_EXPR_LEN));
        assert_eq!(try_evaluate(&long), Err(ExprError::TooLong));
    }

    #[test]
    fn non_ascii_letters_are_rejected() {
        assert_eq!(try_evaluate("1+一"), Err(ExprError::InvalidChars));
        assert_eq!(try_evaluate("1+abc"), Err(ExprError::InvalidChars));
    }

    #[test]
    fn plain_numbers_have_no_operator() {
        assert_eq!(try_evaluate("2024"), Err(ExprError::NoOperator));
        assert_eq!(try_evaluate("3.14"), Err(ExprError::NoOperator));
    }

    #[test]
    fn division_by_zero_is_not_finite() {
        assert!(matches!(
            try_evaluate("1/0"),
            Err(ExprError::NotFinite) | Err(ExprError::Parse)
        ));
        assert_eq!(evaluate("0/0"), None);
    }

    #[test]
    fn trailing_operator_is_a_parse_error() {
        assert_eq!(try_evaluate("1+"), Err(ExprError::Parse));
    }

    #[test]
    fn overflow_is_not_finite() {
        assert_eq!(evaluate("9^9999"), None);
    }
}
