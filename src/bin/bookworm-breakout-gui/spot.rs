//! Sharing your listening position with Audible, so its own apps pick up where you stopped.
use bookworm_breakout::Result;

use crate::library::client_for;

/// Where Audible thinks you are, in seconds.
pub fn fetch(asin: &str) -> Result<Option<f64>> {
    client_for(asin)?.position(asin)
}

/// Tells Audible where you are.
pub fn send(asin: &str, seconds: f64) -> Result<()> {
    client_for(asin)?.set_position(asin, seconds)
}
