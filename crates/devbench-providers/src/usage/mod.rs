//! How many tokens Claude Code and Codex used on this host, and what that would cost at API
//! prices: read from the transcripts both keep of every session ([`records`], [`scan`]), counted
//! once, priced ([`pricing`]) and summed by day or hour, provider and model ([`service`]).

pub mod pricing;
pub mod records;
pub mod scan;
pub mod service;

pub use service::{TranscriptDirectory, UsageService, check_window, transcript_directories};

/// Reading JSON values by kind, where a field may be missing or of another kind.
pub(crate) mod val {
    use serde_json::Value;

    /// A finite number.
    pub fn number(value: Option<&Value>) -> Option<f64> {
        value.and_then(Value::as_f64).filter(|number| number.is_finite())
    }

    pub fn string(value: Option<&Value>) -> Option<&str> {
        value.and_then(Value::as_str)
    }

    pub fn object(value: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
        value.and_then(Value::as_object)
    }
}
