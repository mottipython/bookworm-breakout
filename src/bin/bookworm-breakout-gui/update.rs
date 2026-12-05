//! Asks GitHub once per start whether a newer release is out. Sends nothing but the request itself.

pub const PAGE: &str = "https://github.com/mottipython/bookworm-breakout/releases/latest";

/// The newer release's tag, if there is one.
pub fn newer() -> Option<String> {
    let mut reply = ureq::get("https://api.github.com/repos/mottipython/bookworm-breakout/releases/latest")
        .header("User-Agent", "bookworm-breakout")
        .header("Accept", "application/vnd.github+json")
        .call()
        .ok()?;
    let json: serde_json::Value = serde_json::from_str(&reply.body_mut().read_to_string().ok()?).ok()?;
    let tag = json["tag_name"].as_str()?;
    (version(tag)? > version(env!("CARGO_PKG_VERSION"))?).then(|| tag.to_owned())
}

/// `v1.2.3` as (1, 2, 3); pre-release suffixes are ignored.
fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim_start_matches('v').split(['.', '-']).map(|p| p.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_compare_by_number() {
        use super::version;
        assert!(version("v0.10.0") > version("0.9.9"));
        assert_eq!(version("v1.2.3-rc1"), Some((1, 2, 3)));
        assert_eq!(version("nightly"), None);
    }
}
