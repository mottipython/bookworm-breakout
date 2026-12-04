//! Sharing your listening position with Audible, so its own apps pick up where you stopped.
use bookworm_breakout::{Result, platform, run};

fn valid(asin: &str) -> Result<()> {
    if asin.len() == 10 && asin.chars().all(|c| c.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err("odd ASIN".into())
    }
}

fn api(args: &[&str]) -> Result<serde_json::Value> {
    let text = run(platform::command(platform::audible()).arg("api").args(args))?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Where Audible thinks you are, in seconds.
pub fn fetch(asin: &str) -> Result<Option<f64>> {
    valid(asin)?;
    let json = api(&["1.0/annotations/lastpositions", "-p", &format!("asins={asin}")])?;
    let heard = &json["asin_last_position_heard_annots"][0]["last_position_heard"];
    if heard["status"].as_str() != Some("Exists") {
        return Ok(None);
    }
    Ok(heard["position_ms"].as_f64().map(|ms| ms / 1000.0))
}

/// Tells Audible where you are.
pub fn send(asin: &str, seconds: f64) -> Result<()> {
    valid(asin)?;
    let meta = api(&[
        &format!("1.0/content/{asin}/metadata"),
        "-p",
        "response_groups=content_reference",
    ])?;
    let acr = meta["content_metadata"]["content_reference"]["acr"]
        .as_str()
        .ok_or("Audible gave no content reference")?;
    let body = serde_json::json!({ "acr": acr, "asin": asin, "position_ms": (seconds * 1000.0) as u64 });
    api(&[
        "-m",
        "put",
        &format!("1.0/lastpositions/{asin}"),
        "-b",
        &body.to_string(),
    ])
    .map(|_| ())
}
