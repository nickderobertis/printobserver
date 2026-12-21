//! The rendering a supervision turn's prompt carries a document in: compact
//! JSON with what the agent never reads taken out.
//!
//! It is declared here, beside the document types it renders, so that the
//! harness filling a turn's prompt and a measurement of what that prompt costs
//! call the same code rather than two copies of it.
//!
//! Every call of a session re-reads every check's prompt, so a field no
//! judgement or command uses is paid for again on each of them. Out are an
//! image's content digest, which identifies stored bytes the agent opens by
//! path, and an event's `raw` body, the producer's own undecoded copy of the
//! payload beside it; a reading inside its range is shown as its value alone,
//! and one outside it keeps its flag.

use serde::Serialize;

use crate::Reported;
use crate::serde_json::{self, Value};

/// `value` as a turn's prompt shows it.
///
/// # Errors
///
/// The serializer's own error when `value` cannot be written as JSON.
pub fn shown<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    shown_without(value, &[], &[])
}

/// [`shown`], leaving out `fields` at the top and `payload_fields` inside its
/// `payload`.
///
/// # Errors
///
/// The serializer's own error when `value` cannot be written as JSON.
pub fn shown_without<T: Serialize>(
    value: &T,
    fields: &[&str],
    payload_fields: &[&str],
) -> Result<String, serde_json::Error> {
    let mut value = serde_json::to_value(value)?;
    if let Value::Object(top) = &mut value {
        top.remove("raw");
        for field in fields {
            top.remove(*field);
        }
        if let Some(Value::Object(payload)) = top.get_mut("payload") {
            for field in payload_fields {
                payload.remove(*field);
            }
        }
    }
    trimmed(&mut value);
    serde_json::to_string(&value)
}

/// Take every content digest out of `value`, at every depth, and show each
/// in-range reading as its value.
///
/// A reading is whatever [`Reported`]'s own deserializer reads as one, which
/// refuses an object carrying any other field, so the shape is that type's
/// rather than restated here.
fn trimmed(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.remove("sha256");
            for field in fields.values_mut() {
                trimmed(field);
                let in_range = field
                    .is_object()
                    .then(|| serde_json::from_value::<Reported<f64>>(field.clone()).ok())
                    .flatten()
                    .filter(|reading| !reading.out_of_range());
                if let Some(reading) = in_range {
                    *field = Value::from(reading.value());
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(trimmed),
        _ => {}
    }
}
