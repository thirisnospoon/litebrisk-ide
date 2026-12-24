//! What a framework refuses, in plain words: Pydantic's, Django's and REST framework's codes.

use super::Problem;
use crate::explain::{say, Sentence};
use i18n::mark;

/// What was expected. `None`: the framework's own message says it best.
pub fn sentence(p: &Problem) -> Option<Sentence> {
    // The hook writes text as Python does, in quotes.
    let limit = |name: &str| {
        let v = p.limits.get(name)?.as_str();
        let bare = |q: char| v.strip_prefix(q)?.strip_suffix(q);
        Some(bare('\'').or_else(|| bare('"')).unwrap_or(v).to_string()).filter(|v| !v.is_empty())
    };
    let with = |english: &'static str, name: &str| Some(say(english, &[("n", &limit(name)?)]));
    let plain = |english: &'static str| Some(say(english, &[]));
    match p.code.as_str() {
        "missing" | "required" => plain(mark("Nothing came, and a value is required.")),
        "blank" => plain(mark("It came empty, and a value is required.")),
        "null" => plain(mark("It came as null, and a value is required.")),
        "int_parsing" | "int_type" | "int_from_float" | "int_parsing_size" => plain(mark("A whole number was expected.")),
        "float_parsing" | "float_type" | "decimal_parsing" | "decimal_type" => plain(mark("A number was expected.")),
        "finite_number" => plain(mark("An ordinary number was expected, not infinity or NaN.")),
        "bool_parsing" | "bool_type" => plain(mark("True or false was expected.")),
        "string_type" => plain(mark("Text was expected.")),
        "string_too_short" | "min_length" => match limit("min_length") {
            Some(n) => Some(say(mark("Text of at least {n} characters was expected."), &[("n", &n)])),
            None => with(mark("Text of at least {n} characters was expected."), "limit_value"),
        },
        "string_too_long" | "max_length" => match limit("max_length") {
            Some(n) => Some(say(mark("Text of at most {n} characters was expected."), &[("n", &n)])),
            None => with(mark("Text of at most {n} characters was expected."), "limit_value"),
        },
        "string_pattern_mismatch" => with(mark("Text that matches the pattern `{n}` was expected."), "pattern"),
        "greater_than" => with(mark("A value greater than {n} was expected."), "gt"),
        "greater_than_equal" => with(mark("A value of at least {n} was expected."), "ge"),
        "min_value" => with(mark("A value of at least {n} was expected."), "limit_value"),
        "less_than" => with(mark("A value less than {n} was expected."), "lt"),
        "less_than_equal" => with(mark("A value of at most {n} was expected."), "le"),
        "max_value" => with(mark("A value of at most {n} was expected."), "limit_value"),
        "multiple_of" => with(mark("A multiple of {n} was expected."), "multiple_of"),
        "literal_error" | "enum" => with(mark("One of these was expected: {n}."), "expected"),
        "invalid_choice" => plain(mark("One of the listed choices was expected.")),
        "json_invalid" => plain(mark("The body is not valid JSON.")),
        "date_type" | "date_parsing" | "date_from_datetime_parsing" | "date_from_datetime_inexact" => {
            plain(mark("A date was expected, such as 2026-01-31."))
        }
        "datetime_type" | "datetime_parsing" | "datetime_from_date_parsing" | "datetime_object_invalid" => {
            plain(mark("A date with a time was expected, such as 2026-01-31T12:30:00."))
        }
        "time_type" | "time_parsing" => plain(mark("A time was expected, such as 12:30:00.")),
        "timezone_aware" => plain(mark("A time with its time zone was expected, such as 12:30:00+02:00.")),
        "uuid_parsing" | "uuid_type" => plain(mark("A UUID was expected.")),
        "url_parsing" | "url_type" => plain(mark("A full URL was expected, such as https://example.com.")),
        "list_type" | "not_a_list" | "tuple_type" | "set_type" => plain(mark("A list was expected.")),
        "dict_type" | "not_a_dict" | "model_type" | "model_attributes_type" => plain(mark("An object with fields was expected.")),
        "too_short" => with(mark("At least {n} items were expected."), "min_length"),
        "too_long" => with(mark("At most {n} items were expected."), "max_length"),
        "extra_forbidden" => plain(mark("The model has no such field, and it takes no others.")),
        "unique" | "unique_together" => plain(mark("Another record has this value already.")),
        "does_not_exist" => plain(mark("No record has this id.")),
        _ => None,
    }
}
