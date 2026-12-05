//! Sharing your listening position with Audible, so its own apps pick up where you stopped.
use bookworm_breakout::{Result, audible};

fn client() -> Result<audible::Client> {
    audible::Client::load(&audible::auth_file())
}

/// Where Audible thinks you are, in seconds.
pub fn fetch(asin: &str) -> Result<Option<f64>> {
    client()?.position(asin)
}

/// Tells Audible where you are.
pub fn send(asin: &str, seconds: f64) -> Result<()> {
    client()?.set_position(asin, seconds)
}
