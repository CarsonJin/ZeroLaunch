//! Integration tests for the strict arithmetic evaluator (acceptance 2).

use zr_core::expr::{ExprError, MAX_EXPR_LEN, evaluate, try_evaluate};
use zr_core::model::{Action, ItemSource};
use zr_core::provider::expr::{calc_result, evaluate_to_result, format_value};
use zr_core::router::{Route, route_with};

#[test]
fn required_positive_examples() {
    assert_eq!(try_evaluate("2+3*4"), Ok(14.0));
    assert_eq!(try_evaluate("(1+2)**3"), Ok(27.0));
    assert_eq!(try_evaluate("2^10"), Ok(1024.0));
    assert_eq!(try_evaluate("-2.5/2"), Ok(-1.25));
    assert_eq!(try_evaluate("-2.5 / 2"), Ok(-1.25));
    assert_eq!(try_evaluate("2**10"), Ok(1024.0));
    assert_eq!(try_evaluate("  (1 + 2) * 3  "), Ok(9.0));
    assert_eq!(try_evaluate("10 - 3 - 2"), Ok(5.0));
    assert_eq!(try_evaluate("7 / 2"), Ok(3.5));
}

#[test]
fn division_by_zero_is_rejected() {
    // meval evaluates 1/0 to +inf, which is rejected as non-finite.
    assert_eq!(try_evaluate("1/0"), Err(ExprError::NotFinite));
    assert_eq!(try_evaluate("0/0"), Err(ExprError::NotFinite));
    assert_eq!(evaluate("1/0"), None);
    assert_eq!(evaluate("0/0"), None);
    // Positive control: the same shape with a non-zero divisor succeeds.
    assert_eq!(try_evaluate("1/2"), Ok(0.5));
}

#[test]
fn letters_and_chinese_are_rejected() {
    assert_eq!(try_evaluate("abc"), Err(ExprError::InvalidChars));
    assert_eq!(try_evaluate("1+abc"), Err(ExprError::InvalidChars));
    assert_eq!(try_evaluate("1+\u{4e00}"), Err(ExprError::InvalidChars));
    assert_eq!(try_evaluate("2+3a"), Err(ExprError::InvalidChars));
}

#[test]
fn plain_numbers_have_no_operator() {
    assert_eq!(try_evaluate("2024"), Err(ExprError::NoOperator));
    assert_eq!(try_evaluate("3.14"), Err(ExprError::NoOperator));
    assert_eq!(try_evaluate("(2024)"), Err(ExprError::NoOperator));
    // No operator character at all -> NoOperator (not Parse).
    assert_eq!(try_evaluate("1 2"), Err(ExprError::NoOperator));
    assert_eq!(try_evaluate("()"), Err(ExprError::NoOperator));
    assert_eq!(evaluate("2024"), None);
}

#[test]
fn incomplete_or_malformed_expressions_are_parse_errors() {
    assert_eq!(try_evaluate("1+"), Err(ExprError::Parse));
    assert_eq!(try_evaluate("1+*2"), Err(ExprError::Parse));
    assert_eq!(try_evaluate("(1+2"), Err(ExprError::Parse));
    assert_eq!(try_evaluate("1+2)"), Err(ExprError::Parse));
}

#[test]
fn overflow_and_nan_are_rejected() {
    assert_eq!(try_evaluate("9^9999"), Err(ExprError::NotFinite));
    assert_eq!(try_evaluate("10^400"), Err(ExprError::NotFinite));
    assert_eq!(evaluate("9^9999"), None);
    // finite large result still accepted? 10^308 is finite (≈1e308).
    assert!(matches!(try_evaluate("10^308"), Ok(v) if v.is_finite()));
}

#[test]
fn empty_and_too_long_inputs() {
    assert_eq!(try_evaluate(""), Err(ExprError::Empty));
    assert_eq!(try_evaluate("   \t "), Err(ExprError::Empty));
    // Boundary positive control: exactly MAX_EXPR_LEN chars is accepted.
    let exactly_max = format!("1+{}", "1".repeat(MAX_EXPR_LEN - 2));
    assert_eq!(exactly_max.chars().count(), MAX_EXPR_LEN);
    assert!(matches!(try_evaluate(&exactly_max), Ok(v) if v.is_finite()));
    // One char over the cap is rejected.
    let too_long = format!("1+{}", "1".repeat(MAX_EXPR_LEN - 1));
    assert_eq!(too_long.chars().count(), MAX_EXPR_LEN + 1);
    assert_eq!(try_evaluate(&too_long), Err(ExprError::TooLong));
    // A too-long input full of invalid chars still reports TooLong (checked first).
    let long_letters = "a".repeat(MAX_EXPR_LEN + 1);
    assert_eq!(try_evaluate(&long_letters), Err(ExprError::TooLong));
}

#[test]
fn provider_result_row_and_formatting() {
    let item = calc_result("2+3*4", 14.0);
    assert_eq!(item.title, "14");
    assert_eq!(item.subtitle, "2+3*4");
    assert_eq!(item.source, ItemSource::Calc);
    assert_eq!(item.action, Action::CopyText("14".to_string()));

    let item = evaluate_to_result("(1+2)**3").expect("valid expression");
    assert_eq!(item.title, "27");
    assert_eq!(item.action, Action::CopyText("27".to_string()));
    assert!(evaluate_to_result("1/0").is_none());
    assert!(evaluate_to_result("2024").is_none());

    assert_eq!(format_value(1024.0), "1024");
    assert_eq!(format_value(-1.25), "-1.25");
    assert_eq!(format_value(1.0 / 3.0), "0.3333333333");
    assert_eq!(format_value(-0.0), "0");
}

#[test]
fn router_agrees_with_evaluator_for_required_cases() {
    struct NoPaths;
    impl zr_core::router::RouteEnv for NoPaths {
        fn env_var(&self, _name: &str) -> Option<String> {
            None
        }
        fn path_exists(&self, _path: &std::path::Path) -> bool {
            false
        }
    }
    let env = NoPaths;
    let calc_cases = [
        ("2+3*4", 14.0),
        ("(1+2)**3", 27.0),
        ("2^10", 1024.0),
        ("-2.5/2", -1.25),
    ];
    for (input, value) in calc_cases {
        match route_with(input, &env) {
            Route::Calc { expr, value: got } => {
                assert_eq!(expr, input);
                assert_eq!(got, value);
            }
            other => panic!("expected Calc for {input}, got {other:?}"),
        }
    }
    for non_calc in ["1/0", "abc", "2024", "1+", "9^9999", "0/0"] {
        match route_with(non_calc, &env) {
            Route::Search { query } => assert_eq!(query, non_calc),
            other => panic!("expected Search for {non_calc}, got {other:?}"),
        }
    }
}
