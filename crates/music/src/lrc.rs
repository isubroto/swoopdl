//! Format user-supplied timed text.
use std::time::Duration;
pub fn line(time: Duration, text: &str) -> String {
    format!(
        "[{:02}:{:02}.{:02}]{}",
        time.as_secs() / 60,
        time.as_secs() % 60,
        time.subsec_millis() / 10,
        text.replace(['\r', '\n'], " ")
    )
}
