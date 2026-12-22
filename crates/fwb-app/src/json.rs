//! JSON the way the C++ firmware (`ArduinoJson`) wrote and read it: whole floats without a fraction, others as their
//! shortest decimal form, and lenient reading of values of another type.

use serde_json::{Number, Value};

/// An object with these fields, moved in: the `json!` macro copies nested values, and on the board a settings reply
/// held twice or three times over is what runs out of memory.
pub(crate) fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// A float as the C++ firmware printed it: `ArduinoJson` shows one with at most seven significant digits (six decimals
/// below ten, five below a hundred), so a stored 1.3000001 reads 1.3.
pub(crate) fn number(x: f32) -> Value {
    if !x.is_finite() {
        return Value::Null;
    }
    let magnitude = f64::from(x).abs();
    let mut whole = magnitude.trunc();
    let mut places = 6;
    let mut left = whole;
    while left >= 10.0 && places > 0 {
        left /= 10.0;
        places -= 1;
    }
    let scale = 10_f64.powi(places);
    // half rounds away from zero
    let mut part = ((magnitude - whole) * scale).round();
    if part >= scale {
        whole += 1.0;
        part = 0.0;
    }
    let rounded = (whole * scale + part) / scale;
    let text = format!("{}", if x < 0.0 { -rounded } else { rounded });
    if let Ok(whole) = text.parse::<i64>() {
        return Value::from(whole);
    }
    text.parse::<f64>()
        .ok()
        .and_then(Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

/// How deep JSON from the network may nest: the parser calls itself for every level, 256 bytes each of a task's small
/// stack. Nothing the relay reads goes past six.
const MAX_DEPTH: usize = 12;
/// About how much memory the parsed values of one request may take; a full settings import takes under half of it.
const MAX_COST: usize = 48 * 1024;

/// Whether parsing `data` would stay within a task's stack and the board's memory: a failed allocation, like a stack
/// that runs out, restarts the board. An estimate from the punctuation, on the high side.
fn affordable(data: &[u8]) -> bool {
    let (mut depth, mut cost) = (0_usize, 0_usize);
    let (mut text, mut escaped) = (false, false);
    for &byte in data {
        if text {
            cost += 1;
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                text = false;
            }
            continue;
        }
        match byte {
            b'"' => {
                text = true;
                cost += 16;
            }
            // an object's first node, which holds several entries
            b'{' => {
                depth += 1;
                cost += 448;
            }
            b'[' => {
                depth += 1;
                cost += 48;
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            b',' => cost += 48,
            _ => {}
        }
        if depth > MAX_DEPTH || cost > MAX_COST {
            return false;
        }
    }
    true
}

/// JSON that came from the network; `None` when it is not JSON, or is too deep or too large to parse.
pub(crate) fn from_network(data: &[u8]) -> Option<Value> {
    affordable(data).then(|| serde_json::from_slice(data).ok()).flatten()
}

/// A value read as a float: numbers, switches (1 or 0) and numeric strings; anything else is 0.
#[expect(clippy::cast_possible_truncation, reason = "settings are small numbers")]
pub(crate) fn as_f32(value: &Value) -> f32 {
    match value {
        Value::Number(n) => n.as_f64().map_or(0.0, |v| v as f32),
        Value::Bool(b) => f32::from(u8::from(*b)),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// A value read as a whole number, fractions cut off.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a float to int cast saturates, which is wanted"
)]
pub(crate) fn as_i32(value: &Value) -> i32 {
    match value.as_i64() {
        Some(n) => i32::try_from(n).unwrap_or(if n < 0 { i32::MIN } else { i32::MAX }),
        None => as_f32(value) as i32,
    }
}

/// A value read as a switch.
pub(crate) fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        _ => true,
    }
}

/// A value read as text: strings as they are, anything else as its JSON.
pub(crate) fn as_text(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// The value under `key`, unless it is missing or null.
pub(crate) fn field<'a>(object: &'a Value, key: &str) -> Option<&'a Value> {
    object.get(key).filter(|v| !v.is_null())
}

/// As [`field`], or null.
pub(crate) fn part<'a>(object: &'a Value, key: &str) -> &'a Value {
    object.get(key).unwrap_or(&Value::Null)
}

/// Lower-case hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|b| [b >> 4, b & 15])
        .map(|n| char::from(DIGITS.get(usize::from(n)).copied().unwrap_or(b'0')))
        .collect()
}

/// The value of one hex digit.
pub(crate) fn hex_digit(c: u8) -> Option<u8> {
    char::from(c).to_digit(16).and_then(|d| u8::try_from(d).ok())
}

/// The bytes of a hex string; `None` when it is not one.
pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|&[high, low]| Some(hex_digit(high)? * 16 + hex_digit(low)?))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn numbers_print_like_the_cpp_firmware() {
        for (x, want) in [
            (0.6, "0.6"),
            (1.0, "1"),
            (1.2, "1.2"),
            (0.5, "0.5"),
            (-20.0, "-20"),
            (15.3, "15.3"),
            (1.300_000_1, "1.3"),
            (0.999_999_94, "1"),
            (-0.0, "0"),
        ] {
            assert_eq!(number(x).to_string(), want);
        }
    }

    #[test]
    fn lenient_reading() {
        assert!((as_f32(&json!("0.5")) - 0.5).abs() < 1e-6);
        assert_eq!(as_i32(&json!(7.9)), 7);
        assert!(as_bool(&json!(1)) && !as_bool(&json!(0)));
        assert_eq!(unhex("0aFF"), Some(vec![10, 255]));
        assert_eq!(unhex("0g"), None);
    }

    #[test]
    fn what_the_network_may_ask_to_be_parsed() {
        assert!(from_network(br#"{"a":[1,{"b":"[[[[[[[[[[[[[[[[[[[["}]}"#).is_some());
        // brackets inside a string do not count, escaped quotes do not end it
        assert!(from_network(br#"{"a":"\"[[[[[[[[[[[[[[[["}"#).is_some());
        let deep = |n: usize| [vec![b'['; n], vec![b']'; n]].concat();
        assert!(from_network(&deep(12)).is_some());
        assert!(from_network(&deep(13)).is_none());
        assert!(from_network(&deep(100_000)).is_none());
        // many small values, many small objects
        assert!(from_network(format!("[{}0]", "0,".repeat(8000)).as_bytes()).is_none());
        assert!(from_network(format!("[{}{{}}]", r#"{"":0},"#.repeat(200)).as_bytes()).is_none());
        // one long string is only its own size
        assert!(from_network(format!("[\"{}\"]", "x".repeat(16_000)).as_bytes()).is_some());
    }
}
