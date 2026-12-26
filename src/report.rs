//! Short stable error codes, and the scrubbed, prefilled GitHub issue behind "Report this".
use crate::CANCELLED;

pub const SIGN_IN: &str = "BB-AUTH-01";
pub const REGISTER: &str = "BB-AUTH-02";
pub const LIBRARY: &str = "BB-LIB-01";
pub const LICENCE_DENIED: &str = "BB-LIC-01";
pub const LICENCE_ERROR: &str = "BB-LIC-02";
pub const DOWNLOAD: &str = "BB-DL-01";
pub const ACTIVATION: &str = "BB-ACT-01";
pub const VOUCHER: &str = "BB-VCH-01";
pub const CONVERT: &str = "BB-CNV-01";
pub const FFMPEG_MISSING: &str = "BB-FFM-01";

const ISSUES: &str = "https://github.com/mottipython/bookworm-breakout/issues/new";

/// Puts `[code]` in front of a message, unless it already has one or is the cancel marker.
pub fn coded(code: &str, message: impl std::fmt::Display) -> String {
    let message = message.to_string();
    if message == CANCELLED || code_of(&message).is_some() {
        message
    } else {
        format!("[{code}] {message}")
    }
}

/// The `BB-XXX-00` code in a log line, if there is one.
pub fn code_of(line: &str) -> Option<&str> {
    let start = line.find("[BB-")? + 1;
    let code = line[start..].split(']').next()?;
    let b = code.as_bytes();
    let shape = b.len() >= 8
        && b[3..].iter().position(|&c| c == b'-').is_some_and(|dash| {
            let (name, num) = (&b[3..3 + dash], &b[4 + dash..]);
            (2..=3).contains(&name.len())
                && name.iter().all(u8::is_ascii_uppercase)
                && num.len() == 2
                && num.iter().all(u8::is_ascii_digit)
        });
    shape.then_some(code)
}

/// Removes what is personal from an error text: paths, ASINs, emails, tokens and URL queries.
/// Keeps whole words up to 300 characters, so scrubbing the result again changes nothing:
/// a word cut in half could read as a token on the second pass.
pub fn scrub(text: &str) -> String {
    const MAX: usize = 300;
    let mut out = String::new();
    let mut len = 0;
    for word in text.split_whitespace().map(scrub_word) {
        let sep = usize::from(len > 0);
        let n = word.chars().count();
        let cut = len + sep + n > MAX;
        let (word, n) = if cut { ("<cut>".to_owned(), 5) } else { (word, n) };
        if len + sep + n > MAX {
            break;
        }
        if sep == 1 {
            out.push(' ');
        }
        out.push_str(&word);
        len += sep + n;
        if cut {
            break;
        }
    }
    out
}

fn scrub_word(word: &str) -> String {
    let is_edge = |c: char| "\"'()[]<>,;:!".contains(c);
    let core = word.trim_matches(is_edge);
    if core.is_empty() {
        return word.to_owned();
    }
    let (head, rest) = word.split_at(word.find(core).unwrap_or(0));
    let tail = &rest[core.len()..];
    let core = if core.starts_with("http://") || core.starts_with("https://") {
        mask_asins(core.split(['?', '#']).next().unwrap_or_default())
    } else if core.contains(['/', '\\']) || core.starts_with('~') {
        "<path>".to_owned()
    } else if core.contains('@') {
        "<email>".to_owned()
    } else if core.len() >= 24
        && core
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+=_-.~%|".contains(c))
    {
        "<secret>".to_owned()
    } else {
        mask_asins(core)
    };
    format!("{head}{core}{tail}")
}

fn mask_asins(text: &str) -> String {
    let flush = |run: &str| {
        let digits = run.bytes().filter(u8::is_ascii_digit).count();
        let asin = run.len() == 10 && digits > 0 && (digits == 10 || run.starts_with('B'));
        if asin { "<asin>" } else { run }.to_owned()
    };
    let mut out = String::new();
    let mut run = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            run.push(c);
        } else {
            out.push_str(&flush(&run));
            run.clear();
            out.push(c);
        }
    }
    out + &flush(&run)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A new-issue address that fills in the bug report form from a log line.
pub fn issue_url(line: &str) -> String {
    let code = code_of(line).unwrap_or("BB-UNKNOWN");
    let error = scrub(&line.replace(&format!("[{code}]"), ""));
    let os = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    format!(
        "{ISSUES}?template=bug_report.yml&title={}&code={}&version={}&os={}&error={}",
        encode(&format!("[{code}] ")),
        encode(code),
        encode(env!("CARGO_PKG_VERSION")),
        encode(&os),
        encode(&error)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_added_once_and_found() {
        let line = coded(LIBRARY, "Audible said 500");
        assert_eq!(line, "[BB-LIB-01] Audible said 500");
        assert_eq!(coded(DOWNLOAD, &line), line);
        assert_eq!(coded(DOWNLOAD, CANCELLED), CANCELLED);
        assert_eq!(code_of(&format!("Book: {line}")), Some("BB-LIB-01"));
        assert_eq!(code_of("[BB-FFM-01] x"), Some("BB-FFM-01"));
        assert_eq!(code_of("[BB-lib-01] x"), None);
        assert_eq!(code_of("no code [BB-] here"), None);
        assert_eq!(code_of("[BB-LIB-1]"), None);
    }

    #[test]
    fn scrub_removes_personal_bits() {
        let text = "ffmpeg: /home/motti/Books/B09VJ85G7V_Title.aaxc failed for me@example.com \
                    (https://api.audible.com/1.0/content/B09VJ85G7V/licenserequest?token=abc&sig=xyz) \
                    token Atna|EwICIAbcdefghijklmnopqrstuvwxyz0123 C:\\Users\\Bob\\x.aax";
        let out = scrub(text);
        for leak in [
            "motti",
            "B09VJ85G7V",
            "example.com",
            "token=",
            "sig=",
            "Atna",
            "Bob",
            "Books",
        ] {
            assert!(!out.contains(leak), "{leak} leaked: {out}");
        }
        assert!(out.contains("https://api.audible.com/1.0/content/<asin>/licenserequest"));
        assert!(out.contains("<path>") && out.contains("<email>") && out.contains("<secret>"));
    }

    #[test]
    fn scrub_keeps_plain_errors_and_caps_length() {
        assert_eq!(scrub("Audible said 403: no way"), "Audible said 403: no way");
        assert_eq!(scrub("ISBN 0123456789 and B000000000x"), "ISBN <asin> and B000000000x");
        assert_eq!(scrub(&"word ".repeat(200)).chars().count(), 299);
        assert_eq!(scrub(""), "");
    }

    #[test]
    fn scrub_twice_is_scrub_once() {
        // From the fuzzer: the cut at 300 left half a word that the second pass masked.
        let crash = "  \r\t\t\t\t\t\t\t\t\t||||||||||||||||||||||mmmmmmmmmmmmmmmmmmmm5mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm|||||||||||||||||||||||||||||||||||||||||||||||||||||||\0\0\0\0\0\0\0\0\0\t\r\t\t|mmmmm5mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm|||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||||mmmmmmmmmmmmmmmmmmmm5mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm|||||||||||||||||||||||||||||||||||||||||||||||||||||||\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        let dollar = format!("{}$", "w".repeat(400));
        for text in [crash, &dollar] {
            let once = scrub(text);
            assert!(once.chars().count() <= 300);
            assert_eq!(scrub(&once), once);
        }
        assert_eq!(scrub(&dollar), "<cut>");
    }

    #[test]
    fn issue_url_is_filled_and_clean() {
        let url = issue_url("Book B09VJ85G7V: [BB-LIC-01] Audible won't hand this one over: denied, see /home/bob/x");
        assert!(url.starts_with(ISSUES) && url.contains("template=bug_report.yml"));
        assert!(url.contains("&code=BB-LIC-01&"));
        assert!(url.contains(&format!("&version={}", env!("CARGO_PKG_VERSION"))));
        assert!(!url.contains("bob") && !url.contains("B09VJ85G7V"));
        assert!(!url.contains(' ') && url.matches('?').count() == 1);
    }
}
