//! Calculation provider: turns a value into the single dropdown row
//! (requirement 3).

use crate::expr::try_evaluate;
use crate::model::{Action, ItemSource, ResultItem};

/// Formats a calculation value: integers print without a decimal point,
/// fractional values are rounded to at most 10 fractional digits with
/// trailing zeros removed. `-0` prints as `0`; tiny non-zero values that would
/// round to zero fall back to Rust's shortest representation.
pub fn format_value(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let rounded = format!("{value:.10}");
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "0" || trimmed == "-0" || trimmed.is_empty() {
        return format!("{value}");
    }
    trimmed.to_string()
}

/// Builds the result row for a calculation: title = formatted value,
/// subtitle = original expression, Enter copies the value.
pub fn calc_result(expression: &str, value: f64) -> ResultItem {
    let formatted = format_value(value);
    ResultItem {
        title: formatted.clone(),
        subtitle: expression.to_string(),
        source: ItemSource::Calc,
        action: Action::CopyText(formatted),
    }
}

/// Evaluates `expression` and builds the result row, or `None` if the
/// expression is not a valid calculation.
pub fn evaluate_to_result(expression: &str) -> Option<ResultItem> {
    try_evaluate(expression)
        .ok()
        .map(|v| calc_result(expression, v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_value_examples() {
        assert_eq!(format_value(14.0), "14");
        assert_eq!(format_value(27.0), "27");
        assert_eq!(format_value(1024.0), "1024");
        assert_eq!(format_value(-1.25), "-1.25");
        assert_eq!(format_value(0.5), "0.5");
        assert_eq!(format_value(1.0 / 3.0), "0.3333333333");
        assert_eq!(format_value(-0.0), "0");
        assert_eq!(format_value(0.0), "0");
        // 2/3 rounds up at the 10th digit.
        assert_eq!(format_value(2.0 / 3.0), "0.6666666667");
        // Tiny values keep significant digits instead of collapsing to "0".
        assert_eq!(format_value(1e-12), "0.000000000001");
        assert_eq!(format_value(1e-13), "0.0000000000001");
    }

    #[test]
    fn calc_result_row_shape() {
        let item = calc_result("2+3*4", 14.0);
        assert_eq!(item.title, "14");
        assert_eq!(item.subtitle, "2+3*4");
        assert_eq!(item.source, ItemSource::Calc);
        assert_eq!(item.action, Action::CopyText("14".to_string()));
    }

    #[test]
    fn evaluate_to_result_rejects_invalid_expressions() {
        let ok = evaluate_to_result("(1+2)**3").expect("valid expression");
        assert_eq!(ok.title, "27");
        assert_eq!(ok.subtitle, "(1+2)**3");
        assert!(evaluate_to_result("1/0").is_none());
        assert!(evaluate_to_result("abc").is_none());
        assert!(evaluate_to_result("2024").is_none());
        assert!(evaluate_to_result("1+").is_none());
    }
}
