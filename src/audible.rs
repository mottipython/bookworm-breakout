//! Talking to Audible directly: sign-in, signed API calls, the library, licences and downloads.
//!
//! Written from the protocol, which Audible's own iPhone app uses: the app registers as a
//! device and signs each API request with the device's private key.
use crate::{
    Result,
    report::{self, coded},
};
use base64::{Engine, engine::general_purpose::STANDARD as B64, engine::general_purpose::URL_SAFE_NO_PAD as B64URL};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The device the sign-in pretends to be.
const DEVICE_TYPE: &str = "A2CZJZGLK2JJVM";
const APP_VERSION: &str = "4.60";
const OS_VERSION: &str = "26.2";
const SOFTWARE_VERSION: &str = "46000856";

pub struct Locale {
    pub country: &'static str,
    pub domain: &'static str,
    pub marketplace: &'static str,
}

pub const LOCALES: [Locale; 11] = [
    Locale {
        country: "us",
        domain: "com",
        marketplace: "AF2M0KC94RCEA",
    },
    Locale {
        country: "uk",
        domain: "co.uk",
        marketplace: "A2I9A3Q2GNFNGQ",
    },
    Locale {
        country: "de",
        domain: "de",
        marketplace: "AN7V1F1VY261K",
    },
    Locale {
        country: "fr",
        domain: "fr",
        marketplace: "A2728XDNODOQ8T",
    },
    Locale {
        country: "ca",
        domain: "ca",
        marketplace: "A2CQZ5RBY40XE",
    },
    Locale {
        country: "it",
        domain: "it",
        marketplace: "A2N7FU2W2BU2ZC",
    },
    Locale {
        country: "au",
        domain: "com.au",
        marketplace: "AN7EY7DTAW63G",
    },
    Locale {
        country: "in",
        domain: "in",
        marketplace: "AJO3FBRUE6J4S",
    },
    Locale {
        country: "jp",
        domain: "co.jp",
        marketplace: "A1QAP3MOU4173J",
    },
    Locale {
        country: "es",
        domain: "es",
        marketplace: "ALMIKO4SZCSAR",
    },
    Locale {
        country: "br",
        domain: "com.br",
        marketplace: "A10J1VAYUDTYRN",
    },
];

pub fn locale(country: &str) -> Result<&'static Locale> {
    LOCALES
        .iter()
        .find(|l| l.country == country)
        .ok_or_else(|| format!("unknown store {country:?}"))
}

/// A signed-in device, stored in the same JSON file audible-cli uses.
#[derive(Serialize, Deserialize, Clone)]
pub struct Auth {
    pub adp_token: String,
    pub device_private_key: String,
    pub device_info: Value,
    pub customer_info: Value,
    pub locale_code: String,
    #[serde(default)]
    pub activation_bytes: Option<String>,
    /// Fields this app doesn't use, kept so audible-cli can still read the file.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Auth {
    /// Reads a sign-in file, plain JSON or sealed with the keyring key.
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if bytes.starts_with(SEALED) {
            let plain = open(&keyring_key(false)?, &bytes)?;
            return serde_json::from_slice(&plain).map_err(|e| format!("{}: {e}", path.display()));
        }
        let text = String::from_utf8_lossy(&bytes);
        // Older tools saved this file readable by everyone; the device key inside should not be.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
            }
        }
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Writes plain JSON, readable only by the owner.
    pub fn save(&self, path: &Path) -> Result<()> {
        write_private(
            path,
            serde_json::to_string_pretty(self)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )
    }

    /// Saves the sign-in where the app looks for it: sealed when the system keyring works,
    /// else plain JSON as audible-cli writes it.
    pub fn store(&self) -> Result<()> {
        if let Some(path) = override_file() {
            return self.save(&path);
        }
        self.store_to(&sealed_file(), &plain_file())
    }

    /// Saves one more account next to the main one and returns its file.
    pub fn store_extra(&self) -> Result<PathBuf> {
        let dir = crate::platform::audible_dir();
        let taken = extra_accounts();
        let n = (1..)
            .find(|n| !taken.iter().any(|f| account_number(f) == Some(*n)))
            .unwrap_or(1);
        let (sealed, plain) = (
            dir.join(format!("bookworm-account-{n}.sealed")),
            dir.join(format!("bookworm-account-{n}.json")),
        );
        self.store_to(&sealed, &plain)?;
        Ok(if sealed.exists() { sealed } else { plain })
    }

    fn store_to(&self, sealed: &Path, plain: &Path) -> Result<()> {
        match self.seal_to(sealed) {
            Ok(()) => Ok(()),
            // A sealed file we can't refresh must not be shadowed by a stale one, so only fall back without it.
            Err(e) if sealed.exists() => Err(e),
            Err(_) => self.save(plain),
        }
    }

    fn seal(&self) -> Result<()> {
        self.seal_to(&sealed_file())
    }

    fn seal_to(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        write_private(path, &seal(&keyring_key(true)?, &text)?)
    }

    /// The account holder's name and store, for telling accounts apart. Never the email.
    pub fn label(&self) -> String {
        let name = self.customer_info["given_name"]
            .as_str()
            .or(self.customer_info["name"].as_str())
            .unwrap_or("Audible");
        format!("{name} ({})", self.locale_code)
    }

    fn info(&self, section: &str, key: &str) -> Result<String> {
        let value = if section == "device" {
            &self.device_info
        } else {
            &self.customer_info
        };
        value[key]
            .as_str()
            .map(String::from)
            .ok_or_else(|| format!("sign-in is missing {key}"))
    }
}

/// `2026-12-05T19:01:02.123456+00:00Z`: Python's isoformat with a Z added, which Audible accepts.
fn timestamp(now: SystemTime) -> String {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = since.as_secs();
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:06}+00:00Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        since.subsec_micros()
    )
}

/// The DER bytes inside a PEM block.
fn pem_der(pem: &str) -> Result<Vec<u8>> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    B64.decode(body.trim()).map_err(|e| format!("device key: {e}"))
}

/// Percent-encodes a query value the way URL forms do.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn query(params: &[(&str, &str)]) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Signs requests as the registered device and sends them.
pub struct Client {
    pub auth: Auth,
    key: signature::RsaKeyPair,
    domain: &'static str,
    agent: ureq::Agent,
    /// `High` (the default) or `Normal`, Audible's smaller download.
    pub quality: &'static str,
}

impl Client {
    pub fn new(auth: Auth) -> Result<Self> {
        let key = signature::RsaKeyPair::from_der(&pem_der(&auth.device_private_key)?)
            .map_err(|e| format!("device key: {e}"))?;
        let domain = locale(&auth.locale_code)?.domain;
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            // A stalled download fails instead of blocking Cancel until the OS gives up.
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .new_agent();
        Ok(Self {
            auth,
            key,
            domain,
            agent,
            quality: "High",
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::new(Auth::load(path)?)
    }

    /// The app's own sign-in. A plain one is sealed into the keyring the first time;
    /// the plain file stays, since audible-cli may use it.
    pub fn stored() -> Result<Self> {
        let path = auth_file();
        let auth = Auth::load(&path)?;
        if path == plain_file() && override_file().is_none() {
            let _ = auth.seal();
        }
        Self::new(auth)
    }

    pub fn domain(&self) -> &str {
        self.domain
    }

    /// A fresh bearer token from the stored refresh token. Requests are signed with the device
    /// key instead, so only account calls such as [`Client::deregister`] need one.
    fn access_token(&self) -> Result<String> {
        let refresh = self.auth.rest.get("refresh_token").and_then(Value::as_str);
        let refresh = refresh.ok_or("this sign-in has no refresh token")?;
        let mut reply = ureq::post(format!("https://api.amazon.{}/auth/token", self.domain))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .send_form([
                ("app_name", "Audible"),
                ("app_version", APP_VERSION),
                ("source_token", refresh),
                ("requested_token_type", "access_token"),
                ("source_token_type", "refresh_token"),
            ])
            .map_err(|e| e.to_string())?;
        let text = reply.body_mut().read_to_string().map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_str(&text).unwrap_or_default();
        value["access_token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| format!("Amazon wouldn't refresh the sign-in ({})", reply.status().as_u16()))
    }

    /// Removes this computer from the account's devices, as signing out of the Audible app does.
    /// The sign-in file is useless afterwards.
    pub fn deregister(&self) -> Result<()> {
        let token = self.access_token()?;
        let reply = ureq::post(format!("https://api.amazon.{}/auth/deregister", self.domain))
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send(json!({"deregister_all_existing_accounts": false}).to_string())
            .map_err(|e| e.to_string())?;
        if reply.status().is_success() {
            Ok(())
        } else {
            Err(format!("Amazon kept this device ({})", reply.status().as_u16()))
        }
    }

    /// The three `x-adp-*` headers for one request; `path` includes the query string.
    pub fn sign(&self, method: &str, path: &str, body: &[u8], now: SystemTime) -> Result<[(&'static str, String); 3]> {
        let date = timestamp(now);
        let body = String::from_utf8_lossy(body);
        let data = format!("{method}\n{path}\n{date}\n{body}\n{}", self.auth.adp_token);
        let mut sig = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &signature::RSA_PKCS1_SHA256,
                &ring::rand::SystemRandom::new(),
                data.as_bytes(),
                &mut sig,
            )
            .map_err(|_| "could not sign the request")?;
        Ok([
            ("x-adp-token", self.auth.adp_token.clone()),
            ("x-adp-alg", "SHA256withRSA:1.0".into()),
            ("x-adp-signature", format!("{}:{date}", B64.encode(sig))),
        ])
    }

    /// Sends a signed request to `base` + `path` (path with query) and returns the response.
    fn send(
        &self,
        method: &str,
        base: &str,
        path: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let bytes = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
        let url = format!("{base}{path}");
        let mut request = ureq::http::Request::builder().method(method).uri(&url);
        for (name, value) in self.sign(method, path, &bytes, SystemTime::now())? {
            request = request.header(name, value);
        }
        for (name, value) in extra {
            request = request.header(*name, *value);
        }
        let accept = if base.starts_with("https://api.") {
            "application/json"
        } else {
            "*/*"
        };
        request = request.header("Accept", accept);
        if body.is_some() {
            request = request.header("Content-Type", "application/json");
        }
        // A GET must go out with no body at all; some of Audible's servers reject even an empty one.
        let reply = if body.is_some() {
            self.agent.run(request.body(bytes).map_err(|e| e.to_string())?)
        } else {
            self.agent.run(request.body(()).map_err(|e| e.to_string())?)
        };
        reply.map_err(|e| format!("{url}: {e}"))
    }

    /// A JSON API call to `https://api.audible.{domain}/`.
    pub fn api(&self, method: &str, path: &str, params: &[(&str, &str)], body: Option<&Value>) -> Result<Value> {
        let path = if params.is_empty() {
            format!("/{path}")
        } else {
            format!("/{path}?{}", query(params))
        };
        let base = format!("https://api.audible.{}", self.domain);
        let mut reply = self.send(method, &base, &path, body, &[])?;
        let status = reply.status();
        let text = reply
            .body_mut()
            .with_config()
            .limit(512 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        if !status.is_success() {
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v["message"].as_str().map(String::from))
                .unwrap_or_else(|| text.chars().take(200).collect());
            return Err(format!("Audible said {}: {message}", status.as_u16()));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| format!("Audible's answer didn't parse: {e}"))
    }

    pub fn get(&self, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.api("GET", path, params, None)
    }

    /// Every page of a paged list such as `1.0/library`.
    /// The library counts pages from 1 and takes 1000 a page; the wishlist counts from 0 and takes 50.
    fn all_pages(
        &self,
        path: &str,
        field: &str,
        groups: &str,
        (first, size): (u32, usize),
        extra: &[(&str, &str)],
    ) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        let per_page = size.to_string();
        for page in first..first + 200 {
            let page = page.to_string();
            let mut params = vec![
                ("num_results", per_page.as_str()),
                ("page", page.as_str()),
                ("response_groups", groups),
            ];
            params.extend_from_slice(extra);
            let reply = self.get(path, &params)?;
            let batch = reply[field].as_array().cloned().unwrap_or_default();
            let done = batch.len() < size;
            items.extend(batch);
            if done {
                break;
            }
        }
        Ok(items)
    }

    /// The library, flattened into the shape the rest of the app uses. Podcasts are swapped for their episodes.
    pub fn library(&self) -> Result<Vec<Value>> {
        self.library_items().map_err(|e| coded(report::LIBRARY, e))
    }

    fn library_items(&self) -> Result<Vec<Value>> {
        let groups = "contributors,media,product_attrs,product_desc,product_extended_attrs,series,\
                      relationships,is_finished,percent_complete,pdf_url";
        let mut items = Vec::new();
        for item in self.all_pages("1.0/library", "items", groups, (1, 1000), &[])? {
            if !is_podcast(&item) {
                items.push(flatten(&item));
                continue;
            }
            let asin = item["asin"].as_str().unwrap_or_default();
            check_asin(asin)?;
            let episodes = self.all_pages("1.0/library", "items", groups, (1, 1000), &[("parent_asin", asin)])?;
            items.extend(episodes.iter().map(|episode| {
                let mut flat = flatten(episode);
                flat["show"] = item["title"].clone();
                flat["show_asin"] = item["asin"].clone();
                flat
            }));
        }
        Ok(items)
    }

    /// The books of a series from the catalog, as (ASIN, sequence) in the catalog's order. The
    /// sequence is Audible's text: "3", "0.5" for a novella, or empty for another market's edition.
    pub fn series_books(&self, series_asin: &str) -> Result<Vec<(String, String)>> {
        check_asin(series_asin)?;
        let reply = self.get(
            &format!("1.0/catalog/products/{series_asin}"),
            &[("response_groups", "relationships")],
        )?;
        let list = reply["product"]["relationships"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        Ok(list
            .iter()
            .filter(|r| r["relationship_to_product"] == "child" && r["relationship_type"] == "series")
            .filter_map(|r| {
                let asin = r["asin"].as_str().filter(|a| !a.is_empty())?;
                Some((asin.to_owned(), r["sequence"].as_str().unwrap_or_default().to_owned()))
            })
            .collect())
    }

    /// Catalog titles by ASIN, fifty a call.
    pub fn titles(&self, asins: &[String]) -> Result<HashMap<String, String>> {
        let mut found = HashMap::new();
        for chunk in asins.chunks(50) {
            let reply = self.get(
                "1.0/catalog/products",
                &[("asins", &chunk.join(",")), ("response_groups", "product_desc")],
            )?;
            for p in reply["products"].as_array().map(Vec::as_slice).unwrap_or_default() {
                if let (Some(asin), Some(title)) = (p["asin"].as_str(), p["title"].as_str()) {
                    found.insert(asin.to_owned(), title.to_owned());
                }
            }
        }
        Ok(found)
    }

    pub fn wishlist(&self) -> Result<Vec<Value>> {
        let groups = "contributors,media,product_attrs,product_desc,product_extended_attrs,series";
        Ok(self
            .all_pages("1.0/wishlist", "products", groups, (0, 50), &[])?
            .iter()
            .map(flatten)
            .collect())
    }

    /// The four bytes that unlock this account's `.aax` files, as 8 hex digits.
    pub fn activation_bytes(&self) -> Result<String> {
        self.fetch_activation_bytes().map_err(|e| coded(report::ACTIVATION, e))
    }

    fn fetch_activation_bytes(&self) -> Result<String> {
        let path = format!(
            "/license/token?{}",
            query(&[
                ("player_manuf", "Audible,iPhone"),
                ("action", "register"),
                ("player_model", "iPhone")
            ])
        );
        let mut reply = self.send("GET", "https://www.audible.com", &path, None, &[])?;
        let mut blob = Vec::new();
        reply
            .body_mut()
            .as_reader()
            .take(1 << 20)
            .read_to_end(&mut blob)
            .map_err(|e| e.to_string())?;
        activation_from_blob(&blob)
    }

    /// Asks for a download licence. Returns the download address, Audible's codec name and the key and IV.
    pub fn license(&self, asin: &str) -> Result<License> {
        self.request_license(asin).map_err(|e| {
            let code = if e.contains("won't hand") {
                report::LICENCE_DENIED
            } else {
                report::LICENCE_ERROR
            };
            coded(code, e)
        })
    }

    fn request_license(&self, asin: &str) -> Result<License> {
        check_asin(asin)?;
        let body = json!({
            "supported_drm_types": ["Mpeg", "Adrm"],
            "quality": self.quality,
            "consumption_type": "Download",
            "response_groups": "last_position_heard,pdf_url,content_reference",
        });
        let mut id = [0u8; 20];
        ring::rand::SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| "no randomness")?;
        let id: String = id.iter().map(|b| format!("{b:02X}")).collect();
        let path = format!("/1.0/content/{asin}/licenserequest");
        let headers = [
            ("X-Amzn-RequestId", id.as_str()),
            ("X-ADP-SW", "37801821"),
            ("X-ADP-Transport", "WIFI"),
            ("X-ADP-LTO", "120"),
            ("X-Device-Type-Id", DEVICE_TYPE),
            ("device_idiom", "phone"),
        ];
        let base = format!("https://api.audible.{}", self.domain);
        let mut reply = self.send("POST", &base, &path, Some(&body), &headers)?;
        let status = reply.status();
        let text = reply.body_mut().read_to_string().map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_str(&text).unwrap_or_default();
        let content = &value["content_license"];
        // A busy or failing server is not a refusal: report it as such and let `.aax` be tried.
        if content["status_code"] != "Denied" && !status.is_success() {
            let why = value["message"]
                .as_str()
                .map_or_else(|| text.chars().take(200).collect(), String::from);
            return Err(format!("licence request failed ({}): {why}", status.as_u16()));
        }
        if value.is_null() {
            return Err(text.chars().take(200).collect());
        }
        if content["status_code"] == "Denied" || content.is_null() {
            let why = content["message"]
                .as_str()
                .or(value["message"].as_str())
                .unwrap_or("licence denied");
            return Err(format!("Audible won't hand this one over: {why}"));
        }
        let meta = &content["content_metadata"];
        let url = meta["content_url"]["offline_url"]
            .as_str()
            .ok_or("Audible gave no download address")?;
        let voucher = content["license_response"].as_str().ok_or("Audible gave no voucher")?;
        let (key, iv) = decrypt_voucher(
            &self.auth.info("device", "device_type")?,
            &self.auth.info("device", "device_serial_number")?,
            &self.auth.info("customer", "user_id")?,
            asin,
            voucher,
        )?;
        Ok(License {
            size: meta["content_reference"]["content_size_in_bytes"].as_u64(),
            url: url.into(),
            codec: meta["content_reference"]["content_format"]
                .as_str()
                .unwrap_or("AAX")
                .into(),
            key,
            iv,
        })
    }

    /// Opens a signed download stream for an address Audible gave us.
    pub fn open(&self, url: &str) -> Result<(Box<dyn Read + Send>, Option<u64>)> {
        self.open_from(url, 0).map(|(stream, length, _)| (stream, length))
    }

    /// Downloads `url` into `path`, continuing a `.part` left by a run that broke off
    /// when the server takes a Range request.
    fn fetch_to(&self, url: &str, path: &Path, progress: &dyn Fn(f32) -> bool) -> Result<()> {
        let have = fs::metadata(path.with_extension("part")).map_or(0, |m| m.len());
        let (stream, total, start) = self.open_from(url, have)?;
        save_stream(stream, total, start, path, progress)
    }

    /// Like [`Client::open`], from byte `from` on. Returns the stream, the whole file's length
    /// if known, and where the stream starts: `from`, or 0 when the server sends it all again.
    fn open_from(&self, url: &str, from: u64) -> Result<(Box<dyn Read + Send>, Option<u64>, u64)> {
        let (base, path) = split_url(url)?;
        let range = format!("bytes={from}-");
        let extra: &[(&str, &str)] = if from > 0 { &[("Range", &range)] } else { &[] };
        let reply = self
            .send("GET", &base, &path, None, extra)
            .map_err(|e| coded(report::DOWNLOAD, e))?;
        let status = reply.status().as_u16();
        let resumed = status == 206
            && reply
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with(&format!("bytes {from}-")));
        // A `.part` the server won't continue (too long, or a range it didn't honour) starts over.
        if from > 0 && (status == 416 || (status == 206 && !resumed)) {
            return self.open_from(url, 0);
        }
        if !reply.status().is_success() {
            return Err(coded(
                report::DOWNLOAD,
                format!("download refused ({})", reply.status().as_u16()),
            ));
        }
        // A sign-in or error page instead of audio, as the `.aax` address gives when it can't serve.
        let html = reply
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/html"));
        if html {
            return Err(coded(report::DOWNLOAD, "download refused (got a web page, not audio)"));
        }
        let length = reply
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        let start = if resumed { from } else { 0 };
        Ok((
            Box::new(reply.into_body().into_reader()),
            length.map(|l| l + start),
            start,
        ))
    }

    /// The download address of an `.aax` file, for books Audible still offers that way.
    pub fn aax_url(&self, asin: &str, codec: &str) -> String {
        format!(
            "https://www.audible.{}/library/download?{}",
            self.domain,
            query(&[("asin", asin), ("codec", codec)])
        )
    }

    pub fn pdf_url(&self, asin: &str) -> String {
        format!("https://www.audible.{}/companion-file/{asin}", self.domain)
    }
}

impl Client {
    /// Downloads a book plus its companion PDF. Books Audible once sold in parts come whole
    /// through the parent ASIN; it refuses part ASINs ("Audio Part asins are no longer supported").
    /// `progress` gets 0 to 1 and returns false to stop. A book already in `dir` is not fetched again.
    /// `item` is a flattened library entry (see [`flatten`]); its PDF flag and AAX codec are used.
    pub fn download(&self, item: &Value, dir: &Path, progress: &dyn Fn(f32) -> bool) -> Result<Vec<PathBuf>> {
        let text = |key: &str| item[key].as_str().unwrap_or_default();
        let (asin, title) = (text("asin"), text("title"));
        check_asin(asin)?;
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let files = match already_there(dir, asin) {
            Some(found) => vec![found],
            None => vec![self.fetch_audio(asin, title, text("codec"), dir, progress)?],
        };
        for audio in &files {
            self.save_chapters(asin, audio);
        }
        if item["has_pdf"].as_bool().unwrap_or(false) {
            let pdf = dir.join(format!("{asin}_{}.pdf", file_title(title)));
            // The PDF is a bonus: only a cancel stops the book over it.
            if !pdf.exists()
                && let Err(e) = self.fetch_to(&self.pdf_url(asin), &pdf, &|_| progress(1.0))
                && e == crate::CANCELLED
            {
                return Err(e);
            }
        }
        Ok(files)
    }
}

impl Client {
    /// One library item, flattened, with what a download needs.
    pub fn item(&self, asin: &str) -> Result<Value> {
        check_asin(asin)?;
        let groups = "product_attrs,relationships,media,pdf_url";
        let reply = self.get(&format!("1.0/library/{asin}"), &[("response_groups", groups)])?;
        Ok(flatten(&reply["item"]))
    }

    /// The chapter list with real titles, as Audible's metadata reply.
    pub fn chapters(&self, asin: &str) -> Result<Value> {
        check_asin(asin)?;
        self.get(
            &format!("1.0/content/{asin}/metadata"),
            &[
                ("response_groups", "chapter_info,content_reference"),
                ("chapter_titles_type", "Tree"),
                ("quality", "High"),
                ("drm_type", "Adrm"),
            ],
        )
    }

    /// Saves the chapter list beside `audio` as `<stem>-chapters.json`. Failure is not fatal.
    fn save_chapters(&self, asin: &str, audio: &Path) {
        let file = crate::chapters_file(audio);
        if file.exists() {
            return;
        }
        if let Ok(reply) = self.chapters(asin)
            && reply["content_metadata"]["chapter_info"]["chapters"].is_array()
        {
            let _ = write_private(&file, reply.to_string().as_bytes());
        }
    }

    /// Where Audible thinks you are in a book, in seconds.
    /// Bookmarks, clips and notes saved in the Audible app for one title, oldest first.
    pub fn annotations(&self, asin: &str) -> Result<Vec<Annotation>> {
        let path = format!(
            "/FionaCDEServiceEngine/sidecar?{}",
            query(&[("type", "AUDI"), ("key", asin)])
        );
        let mut reply = self.send("GET", "https://cde-ta-g7g.amazon.com", &path, None, &[])?;
        let status = reply.status();
        let text = reply.body_mut().read_to_string().map_err(|e| e.to_string())?;
        if status.as_u16() == 404 {
            return Ok(Vec::new());
        }
        if !status.is_success() {
            return Err(format!("Audible said {} to the bookmarks request", status.as_u16()));
        }
        let json: Value = serde_json::from_str(&text).map_err(|e| format!("bookmarks didn't parse: {e}"))?;
        Ok(parse_annotations(&json))
    }

    pub fn position(&self, asin: &str) -> Result<Option<f64>> {
        check_asin(asin)?;
        let reply = self.get("1.0/annotations/lastpositions", &[("asins", asin)])?;
        let heard = &reply["asin_last_position_heard_annots"][0]["last_position_heard"];
        if heard["status"] != "Exists" {
            return Ok(None);
        }
        Ok(heard["position_ms"].as_f64().map(|ms| ms / 1000.0))
    }

    /// Tells Audible where you are in a book.
    pub fn set_position(&self, asin: &str, seconds: f64) -> Result<()> {
        check_asin(asin)?;
        let meta = self.get(
            &format!("1.0/content/{asin}/metadata"),
            &[("response_groups", "content_reference")],
        )?;
        let acr = meta["content_metadata"]["content_reference"]["acr"]
            .as_str()
            .ok_or("Audible gave no content reference")?;
        let body = json!({"acr": acr, "asin": asin, "position_ms": (seconds * 1000.0) as u64});
        self.api("PUT", &format!("1.0/lastpositions/{asin}"), &[], Some(&body))
            .map(|_| ())
    }
}

impl Client {
    fn fetch_audio(
        &self,
        asin: &str,
        title: &str,
        codec: &str,
        dir: &Path,
        progress: &dyn Fn(f32) -> bool,
    ) -> Result<PathBuf> {
        match self.license(asin) {
            Ok(license) => {
                let path = dir.join(format!(
                    "{asin}_{}-{}.aaxc",
                    file_title(title),
                    file_title(&license.codec)
                ));
                self.fetch_to(&license.url, &path, progress)?;
                let voucher = json!({"content_license": {"asin": asin, "license_response": {"key": license.key, "iv": license.iv}}});
                write_private(&path.with_extension("voucher"), voucher.to_string().as_bytes())?;
                Ok(path)
            }
            // Older books may only come as `.aax`, unlocked with the activation bytes.
            Err(e) if !codec.is_empty() && !e.contains("won't hand") => {
                let path = dir.join(format!("{asin}_{}-{}.aax", file_title(title), file_title(codec)));
                self.fetch_to(&self.aax_url(asin, codec), &path, progress)?;
                Ok(path)
            }
            Err(e) => Err(e),
        }
    }
}

/// A book file audible-cli or this app already downloaded for that ASIN.
fn already_there(dir: &Path, asin: &str) -> Option<PathBuf> {
    let prefix = format!("{asin}_");
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        let ext = p.extension().unwrap_or_default().to_ascii_lowercase();
        // An `.aaxc` is no use without its voucher, so fetch it (and a new licence) again.
        let unlockable = ext == "aax"
            || (ext == "aaxc"
                && fs::read(p.with_extension("voucher")).is_ok_and(|v| serde_json::from_slice::<Value>(&v).is_ok()));
        name.starts_with(&prefix) && unlockable
    })
}

/// A title reduced to letters, digits and underscores, for file names.
fn file_title(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() || c == '.' {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').chars().take(80).collect()
}

/// Copies a download into `path` through a `.part` file, so a stopped download leaves nothing behind.
fn save_stream(
    mut from: Box<dyn Read + Send>,
    length: Option<u64>,
    start: u64,
    path: &Path,
    progress: &dyn Fn(f32) -> bool,
) -> Result<()> {
    let part = path.with_extension("part");
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(start > 0)
            .truncate(start == 0)
            .open(&part)
            .map_err(|e| format!("{}: {e}", part.display()))?;
        let mut buf = vec![0; 1 << 16];
        let (mut done, mut last) = (start, std::time::Instant::now());
        loop {
            let n = from.read(&mut buf).map_err(|e| format!("download broke off: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            if last.elapsed() > Duration::from_millis(250) {
                last = std::time::Instant::now();
                let fraction = length.map_or(0.0, |l| done as f32 / l.max(1) as f32);
                if !progress(fraction) {
                    return Err(crate::CANCELLED.to_owned());
                }
            }
        }
        if length.is_some_and(|l| l != done) {
            return Err("download ended early; it picks up from here next time".into());
        }
        file.sync_all().map_err(|e| e.to_string())
    })();
    match result {
        Ok(()) => fs::rename(&part, path).map_err(|e| e.to_string()),
        // Kept after a broken-off download so the next run continues it; dropped when cancelled.
        Err(e) if e == crate::CANCELLED => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
        Err(e) => Err(coded(report::DOWNLOAD, e)),
    }
}

/// Activation bytes for `.aax` files: from the sign-in file, or fetched once and saved there.
pub fn saved_activation_bytes() -> Result<String> {
    let client = Client::stored().map_err(|_| "not signed in to Audible yet")?;
    if let Some(bytes) = client.auth.activation_bytes.clone().filter(|b| b.len() == 8) {
        return Ok(bytes);
    }
    let bytes = client.activation_bytes()?;
    let mut auth = client.auth;
    auth.activation_bytes = Some(bytes.clone());
    auth.store()?;
    Ok(bytes)
}

fn split_url(url: &str) -> Result<(String, String)> {
    let rest = url.strip_prefix("https://").ok_or("only https downloads are allowed")?;
    let slash = rest.find('/').unwrap_or(rest.len());
    let path = if slash == rest.len() {
        "/".into()
    } else {
        rest[slash..].to_string()
    };
    Ok((format!("https://{}", &rest[..slash]), path))
}

pub struct License {
    pub url: String,
    pub codec: String,
    pub key: String,
    pub iv: String,
    /// What Audible says the download weighs, when it says.
    pub size: Option<u64>,
}

pub fn check_asin(asin: &str) -> Result<()> {
    if asin.len() == 10 && asin.chars().all(|c| c.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(format!("odd ASIN {asin:?}"))
    }
}

/// The activation bytes inside Audible's licence blob.
pub fn activation_from_blob(blob: &[u8]) -> Result<String> {
    let text = String::from_utf8_lossy(blob);
    if text.contains("BAD_LOGIN") || text.contains("Whoops") || !text.contains("group_id") || blob.len() < 0x238 {
        return Err("Audible didn't hand over the activation bytes".into());
    }
    // The tail is eight 70-byte records, each followed by one separator byte.
    let tail = &blob[blob.len() - 0x238..];
    let first = &tail[..4];
    Ok(format!(
        "{:08x}",
        u32::from_le_bytes([first[0], first[1], first[2], first[3]])
    ))
}

/// Unlocks the AES key and IV for an `.aaxc` file from Audible's encrypted voucher.
pub fn decrypt_voucher(
    device_type: &str,
    serial: &str,
    customer: &str,
    asin: &str,
    voucher: &str,
) -> Result<(String, String)> {
    use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
    let seed = format!("{device_type}{serial}{customer}{asin}");
    let digest = ring::digest::digest(&ring::digest::SHA256, seed.as_bytes());
    let (key, iv) = digest.as_ref().split_at(16);
    let mut data = B64
        .decode(voucher.trim())
        .map_err(|e| coded(report::VOUCHER, format!("voucher: {e}")))?;
    let usable = data.len() / 16 * 16;
    let plain = cbc::Decryptor::<aes::Aes128>::new(key.into(), iv.into())
        .decrypt_padded_mut::<NoPadding>(&mut data[..usable])
        .map_err(|_| coded(report::VOUCHER, "voucher didn't decrypt"))?;
    let text = String::from_utf8_lossy(plain);
    let text = text.trim_end_matches('\0');
    let parsed: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let pick = |name: &str| {
        parsed[name].as_str().map(String::from).or_else(|| {
            let marker = format!("\"{name}\":\"");
            let start = text.find(&marker)? + marker.len();
            Some(text[start..start + text[start..].find('"')?].to_owned())
        })
    };
    match (pick("key"), pick("iv")) {
        (Some(key), Some(iv)) if key.len() == 32 && iv.len() == 32 => Ok((key, iv)),
        _ => Err(coded(report::VOUCHER, "voucher didn't decrypt")),
    }
}

/// A podcast show, whose episodes are the things to download.
fn is_podcast(item: &Value) -> bool {
    let kind = item["content_delivery_type"].as_str().unwrap_or_default();
    let has_children = item["relationships"]
        .as_array()
        .is_some_and(|list| list.iter().any(|r| r["relationship_to_product"] == "child"));
    (kind == "Periodical" || kind == "PodcastParent" || item["content_type"] == "Podcast") && has_children
}

/// One library or wishlist item, flattened into simple fields.
pub fn flatten(item: &Value) -> Value {
    let names = |key: &str| {
        item[key]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|p| p["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    let series = &item["series"][0];
    let mut parts: Vec<(u64, &str)> = item["relationships"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["relationship_type"] == "component" && r["relationship_to_product"] == "child")
        .filter_map(|r| {
            let order = r["sort"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .or(r["sort"].as_u64())
                .unwrap_or(0);
            Some((order, r["asin"].as_str()?))
        })
        .collect();
    parts.sort_unstable();
    let parts: Vec<&str> = parts.into_iter().map(|(_, asin)| asin).collect();
    json!({
        "asin": item["asin"],
        "title": item["title"],
        "subtitle": item["subtitle"],
        "authors": names("authors"),
        "narrators": names("narrators"),
        "series_title": series["title"],
        "series_asin": series["asin"],
        "author_ids": item["authors"]
            .as_array()
            .map(|list| list.iter().map(|p| json!({"asin": p["asin"], "name": p["name"]})).collect::<Vec<_>>())
            .unwrap_or_default(),
        "series_sequence": series["sequence"],
        "runtime_length_min": item["runtime_length_min"],
        "release_date": item["release_date"],
        "purchase_date": item["purchase_date"],
        "date_added": item["library_status"]["date_added"],
        "cover_url": item["product_images"]["500"],
        "percent_complete": item["percent_complete"],
        "is_finished": item["is_finished"],
        "extended_product_description": item["publisher_summary"].as_str().or(item["extended_product_description"].as_str()),
        "content_type": item["content_type"],
        "content_delivery_type": item["content_delivery_type"],
        "has_pdf": item["is_pdf_url_available"].as_bool().unwrap_or(false) || item["pdf_url"].is_string(),
        "codec": best_codec(item),
        "parts": parts,
    })
}

/// The best `.aax` codec Audible offers for an item, if any.
fn best_codec(item: &Value) -> Option<String> {
    item["available_codecs"]
        .as_array()?
        .iter()
        .filter_map(|c| {
            let name = c["name"].as_str()?;
            let (rate, bits) = name.strip_prefix("aax_")?.split_once('_')?;
            Some((
                (rate.parse::<u32>().ok()?, bits.parse::<u32>().ok()?),
                c["enhanced_codec"].as_str()?.to_owned(),
            ))
        })
        .max_by_key(|(quality, _)| *quality)
        .map(|(_, codec)| codec)
}

/// The start of a sign-in: the page to open, plus what finishing it needs.
#[derive(Clone)]
pub struct Pending {
    pub url: String,
    pub verifier: String,
    pub serial: String,
    pub country: &'static str,
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "no randomness")?;
    Ok(bytes)
}

fn client_id(serial: &str) -> String {
    format!("{serial}#{DEVICE_TYPE}")
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Builds Amazon's sign-in address for a new device.
pub fn start_sign_in(country: &str) -> Result<Pending> {
    let locale = locale(country)?;
    let verifier = B64URL.encode(random_bytes::<32>()?);
    let challenge = B64URL.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let serial: String = random_bytes::<40>()?
        .iter()
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect();
    let domain = locale.domain;
    let identity = "http://specs.openid.net/auth/2.0/identifier_select";
    let params = [
        ("openid.oa2.response_type", "code"),
        ("openid.oa2.code_challenge_method", "S256"),
        ("openid.oa2.code_challenge", challenge.as_str()),
        (
            "openid.return_to",
            &format!("https://www.amazon.{domain}/ap/maplanding"),
        ),
        ("openid.assoc_handle", &format!("amzn_audible_ios_{}", locale.country)),
        ("openid.identity", identity),
        ("pageId", "amzn_audible_ios"),
        ("accountStatusPolicy", "P1"),
        ("openid.claimed_id", identity),
        ("openid.mode", "checkid_setup"),
        ("openid.ns.oa2", "http://www.amazon.com/ap/ext/oauth/2"),
        ("openid.oa2.client_id", &format!("device:{}", client_id(&serial))),
        ("openid.ns.pape", "http://specs.openid.net/extensions/pape/1.0"),
        ("marketPlaceId", locale.marketplace),
        ("openid.oa2.scope", "device_auth_access"),
        ("forceMobileLayout", "true"),
        ("openid.ns", "http://specs.openid.net/auth/2.0"),
        ("openid.pape.max_auth_age", "0"),
    ];
    Ok(Pending {
        url: format!("https://www.amazon.{domain}/ap/signin?{}", query(&params)),
        verifier,
        serial,
        country: locale.country,
    })
}

/// The authorization code in the address Amazon lands on after signing in.
pub fn code_from(address: &str) -> Result<String> {
    let query = address.split_once('?').map_or("", |(_, q)| q);
    let query = query.split_once('#').map_or(query, |(q, _)| q);
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("openid.oa2.authorization_code="))
        .filter(|code| !code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric() || "-_.~%".contains(c)))
        .map(String::from)
        .ok_or_else(|| {
            coded(
                report::SIGN_IN,
                "that address has no sign-in code in it; copy the whole address of the error page",
            )
        })
}

/// The host and path of an `https://` address, or `None` for anything else.
fn host_and_path(address: &str) -> Option<(&str, &str)> {
    let rest = address.strip_prefix("https://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(end);
    let path = &tail[..tail.find(['?', '#']).unwrap_or(tail.len())];
    Some((host, path))
}

/// One of the Audible stores' own Amazon hosts, such as `www.amazon.co.uk`.
fn is_amazon(host: &str) -> bool {
    host.strip_prefix("www.amazon.")
        .is_some_and(|domain| LOCALES.iter().any(|l| l.domain == domain))
}

/// Whether `address` is the start of a sign-in made by [`start_sign_in`]: Amazon's sign-in page.
pub fn is_sign_in_page(address: &str) -> bool {
    host_and_path(address).is_some_and(|(host, path)| is_amazon(host) && path == "/ap/signin")
}

/// Whether `address` is the page a finished sign-in lands on, with its code. Matched on the host
/// and path: the sign-in page's own address names that page in its query.
pub fn is_landing(address: &str) -> bool {
    host_and_path(address).is_some_and(|(host, path)| is_amazon(host) && path == "/ap/maplanding")
        && code_from(address).is_ok()
}

/// How a sign-in window ended.
#[derive(Debug, PartialEq)]
pub enum SignInWindow {
    /// The address it landed on, for [`finish_sign_in`].
    Landed(String),
    Closed,
    /// No window here (no helper, no display, no web view): sign in in the browser instead.
    Unavailable,
}

/// The helper program that shows Amazon's sign-in in a window of its own.
pub const SIGN_IN_HELPER: &str = "bookworm-breakout-signin";

/// Signs in in a window of the app's own, which catches the landing page itself. `cancel` is
/// asked a few times a second; when it says yes the window is closed.
pub fn sign_in_window(pending: &Pending, cancel: &dyn Fn() -> bool) -> SignInWindow {
    let Some(helper) = crate::platform::bundled(SIGN_IN_HELPER) else {
        return SignInWindow::Unavailable;
    };
    let child = crate::platform::command(helper)
        .arg(&pending.url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn();
    let Ok(mut child) = child else {
        return SignInWindow::Unavailable;
    };
    let status = loop {
        if cancel() {
            let _ = child.kill();
            let _ = child.wait();
            return SignInWindow::Closed;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(150)),
            Err(_) => return SignInWindow::Unavailable,
        }
    };
    // The address holds a one-time code: it is never logged.
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    match status.code() {
        Some(0) if is_landing(out.trim()) => SignInWindow::Landed(out.trim().to_owned()),
        Some(1) => SignInWindow::Closed,
        _ => SignInWindow::Unavailable,
    }
}

/// Finishes a sign-in: registers this computer as a device and returns the new sign-in.
pub fn finish_sign_in(pending: &Pending, address: &str) -> Result<Auth> {
    register(pending, address).map_err(|e| coded(report::REGISTER, e))
}

fn register(pending: &Pending, address: &str) -> Result<Auth> {
    let code = code_from(address)?;
    let domain = locale(pending.country)?.domain;
    let body = json!({
        "requested_token_type": ["bearer", "mac_dms", "website_cookies", "store_authentication_cookie"],
        "cookies": {"website_cookies": [], "domain": format!(".amazon.{domain}")},
        "registration_data": {
            "domain": "Device",
            "app_version": APP_VERSION,
            "device_serial": pending.serial,
            "device_type": DEVICE_TYPE,
            "device_name": "%FIRST_NAME%%FIRST_NAME_POSSESSIVE_STRING%%DUPE_STRATEGY_1ST%Audible for iPhone",
            "os_version": OS_VERSION,
            "software_version": SOFTWARE_VERSION,
            "device_model": "iPhone",
            "app_name": "Audible",
        },
        "auth_data": {
            "client_id": client_id(&pending.serial),
            "authorization_code": code,
            "code_verifier": pending.verifier,
            "code_algorithm": "SHA-256",
            "client_domain": "DeviceLegacy",
        },
        "requested_extensions": ["device_info", "customer_info"],
    });
    let mut reply = ureq::post(format!("https://api.amazon.{domain}/auth/register"))
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|e| e.to_string())?;
    let text = reply.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let value: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let success = &value["response"]["success"];
    if success.is_null() {
        let why = value["response"]["error"]["message"]
            .as_str()
            .unwrap_or("Amazon refused the sign-in");
        return Err(format!("Sign-in failed: {why}"));
    }
    let tokens = &success["tokens"];
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
        + tokens["bearer"]["expires_in"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3600.0);
    let mut rest = Map::new();
    rest.insert("access_token".into(), tokens["bearer"]["access_token"].clone());
    rest.insert("refresh_token".into(), tokens["bearer"]["refresh_token"].clone());
    rest.insert("expires".into(), json!(expires));
    rest.insert(
        "store_authentication_cookie".into(),
        tokens["store_authentication_cookie"].clone(),
    );
    rest.insert("with_username".into(), json!(false));
    let text = |v: &Value| {
        v.as_str()
            .map(String::from)
            .ok_or("Amazon's answer was missing the device key")
    };
    Ok(Auth {
        adp_token: text(&tokens["mac_dms"]["adp_token"])?,
        device_private_key: text(&tokens["mac_dms"]["device_private_key"])?,
        device_info: success["extensions"]["device_info"].clone(),
        customer_info: success["extensions"]["customer_info"].clone(),
        locale_code: pending.country.into(),
        activation_bytes: None,
        rest,
    })
}

/// One bookmark, clip or note from the Audible app. Times are in seconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Annotation {
    pub kind: &'static str,
    pub start: f64,
    pub end: Option<f64>,
    pub created: String,
    pub title: String,
    pub note: String,
}

/// The `payload.records` of a sidecar answer; the last-heard marker is skipped.
pub fn parse_annotations(json: &Value) -> Vec<Annotation> {
    let seconds = |v: &Value| {
        v.as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .or_else(|| v.as_f64())
            .map(|ms| ms / 1000.0)
    };
    let mut list: Vec<Annotation> = json["payload"]["records"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            let kind = match r["type"].as_str()? {
                "audible.bookmark" => "bookmark",
                "audible.clip" => "clip",
                "audible.note" => "note",
                _ => return None,
            };
            let text = |key: &str| r["metadata"][key].as_str().unwrap_or_default().to_owned();
            Some(Annotation {
                kind,
                start: seconds(&r["startPosition"])?,
                end: seconds(&r["endPosition"]),
                created: r["creationTime"].as_str().unwrap_or_default().to_owned(),
                title: text("title"),
                note: text("note"),
            })
        })
        .collect();
    list.sort_by(|a, b| a.start.total_cmp(&b.start));
    list
}

/// Where the sign-in lives: the sealed file when there is one, else audible-cli's plain `audible.json`.
///
/// `BOOKWORM_AUDIBLE_AUTH` points at a different file, which the daily canary uses.
pub fn auth_file() -> PathBuf {
    override_file().unwrap_or_else(|| {
        let sealed = sealed_file();
        if sealed.exists() { sealed } else { plain_file() }
    })
}

fn override_file() -> Option<PathBuf> {
    std::env::var_os("BOOKWORM_AUDIBLE_AUTH")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn plain_file() -> PathBuf {
    crate::platform::audible_dir().join("audible.json")
}

fn sealed_file() -> PathBuf {
    crate::platform::audible_dir().join("bookworm-sign-in.sealed")
}

/// Accounts added after the main one: `bookworm-account-<n>.sealed` (or `.json` without a keyring).
pub fn extra_accounts() -> Vec<PathBuf> {
    if override_file().is_some() {
        return Vec::new();
    }
    let mut list: Vec<PathBuf> = fs::read_dir(crate::platform::audible_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| account_number(p).is_some())
        .collect();
    list.sort_by_key(|p| account_number(p));
    list
}

fn account_number(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix("bookworm-account-")?;
    let number = rest.strip_suffix(".sealed").or_else(|| rest.strip_suffix(".json"))?;
    number.parse().ok()
}

/// Every signed-in account: the main one first, then the added ones.
pub fn accounts() -> Vec<PathBuf> {
    let main = auth_file();
    main.exists()
        .then_some(main)
        .into_iter()
        .chain(extra_accounts())
        .collect()
}

/// The sign-in file an account name (a file name from [`accounts`]) points at, if it is one of ours.
pub fn account_file(name: &str) -> Option<PathBuf> {
    accounts()
        .into_iter()
        .find(|p| p.file_name().is_some_and(|f| f.to_string_lossy() == name))
}

/// audible-cli's plain sign-in, when it is still there next to a sealed one.
pub fn plain_copy_left() -> Option<PathBuf> {
    (override_file().is_none() && sealed_file().exists())
        .then(plain_file)
        .filter(|p| p.exists())
}

const SEALED: &[u8] = b"bookworm-sealed-v1\n";

/// The 32-byte key that seals the sign-in, kept in the system keyring and made on first use.
#[cfg(feature = "keyring")]
fn keyring_key(create: bool) -> Result<[u8; 32]> {
    let entry = keyring::Entry::new("bookworm-breakout", "sign-in key").map_err(|e| format!("keyring: {e}"))?;
    match entry.get_secret() {
        Ok(key) => key
            .try_into()
            .map_err(|_| "keyring: the stored key is the wrong length".into()),
        Err(keyring::Error::NoEntry) if create => {
            let mut key = [0u8; 32];
            SystemRandom::new().fill(&mut key).map_err(|_| "no randomness")?;
            entry.set_secret(&key).map_err(|e| format!("keyring: {e}"))?;
            Ok(key)
        }
        Err(e) => Err(format!("keyring: {e}")),
    }
}

/// Built without a keyring (the server image): sign-ins stay plain mode-600 files.
#[cfg(not(feature = "keyring"))]
fn keyring_key(_create: bool) -> Result<[u8; 32]> {
    Err("keyring: not in this build".into())
}

fn gcm(key: &[u8; 32]) -> Result<aead::LessSafeKey> {
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| "bad sealing key")?,
    ))
}

/// AES-256-GCM: header, 12-byte nonce, ciphertext and tag.
fn seal(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; aead::NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).map_err(|_| "no randomness")?;
    let mut data = plain.to_vec();
    gcm(key)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(SEALED),
            &mut data,
        )
        .map_err(|_| "sealing failed")?;
    Ok([SEALED, &nonce, &data].concat())
}

fn open(key: &[u8; 32], file: &[u8]) -> Result<Vec<u8>> {
    let body = file.strip_prefix(SEALED).ok_or("not a sealed sign-in")?;
    if body.len() < aead::NONCE_LEN {
        return Err("the sealed sign-in is cut short".into());
    }
    let (nonce, data) = body.split_at(aead::NONCE_LEN);
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| "bad nonce")?;
    let mut data = data.to_vec();
    let plain = gcm(key)?
        .open_in_place(nonce, aead::Aad::from(SEALED), &mut data)
        .map_err(|_| "the sealed sign-in does not match the keyring key (damaged, or a different keyring)")?;
    Ok(plain.to_vec())
}

/// Reads a JSON file of the user's. `None` if there is none; one that can't be parsed is copied to
/// `.bad` beside it first, as the next save replaces it.
pub(crate) fn read_saved<T: serde::de::DeserializeOwned>(path: &Path) -> std::io::Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(Some(value)),
        Err(e) => {
            eprintln!("{}: {e}; kept as .bad", path.display());
            write_private(&free_name(&path.with_extension("bad")), &bytes).map_err(std::io::Error::other)?;
            Ok(None)
        }
    }
}

/// The path, or a numbered one beside it if something is already there.
pub(crate) fn free_name(path: &Path) -> PathBuf {
    let numbered = (2..).map(|n| PathBuf::from(format!("{}{n}", path.display())));
    let mut names = std::iter::once(path.to_owned()).chain(numbered);
    names.find(|p| !p.exists()).unwrap_or_else(|| path.to_owned())
}

/// Writes through a `.part` made owner-only from the start, so the file is never half written or readable by others.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let part = path.with_extension("part");
    // A leftover `.part` would keep its old, possibly wider, permissions.
    let _ = fs::remove_file(&part);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&part).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    fs::rename(&part, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "talks to Amazon with a real account"]
    fn refreshes_the_access_token() {
        let token = Client::stored().unwrap().access_token().unwrap();
        assert!(token.starts_with("Atna|"), "unexpected token shape");
    }

    #[test]
    fn a_damaged_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("bookworm-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("marks.json");
        assert_eq!(read_saved::<Vec<u8>>(&file).unwrap(), None);
        fs::write(&file, "[1, 2").unwrap();
        assert_eq!(read_saved::<Vec<u8>>(&file).unwrap(), None);
        write_private(&file, b"[3]").unwrap();
        assert_eq!(read_saved::<Vec<u8>>(&file).unwrap(), Some(vec![3]));
        assert_eq!(fs::read_to_string(dir.join("marks.bad")).unwrap(), "[1, 2");
        // A file that is there but can't be read is an error, not an empty one.
        assert!(read_saved::<Vec<u8>>(&dir).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broken_off_downloads_resume() {
        let dir = std::env::temp_dir().join(format!("bookworm-resume-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let book = dir.join("book.aaxc");
        let part = book.with_extension("part");
        let stream = |b: &'static [u8]| Box::new(std::io::Cursor::new(b)) as Box<dyn Read + Send>;
        assert!(save_stream(stream(b"abc"), Some(6), 0, &book, &|_| true).is_err());
        assert_eq!(fs::read(&part).unwrap(), b"abc");
        save_stream(stream(b"def"), Some(6), 3, &book, &|_| true).unwrap();
        assert_eq!(fs::read(&book).unwrap(), b"abcdef");
        assert!(!part.exists());
        fs::write(&part, "stale").unwrap();
        save_stream(stream(b"fresh"), Some(5), 0, &book, &|_| true).unwrap();
        assert_eq!(fs::read(&book).unwrap(), b"fresh");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn aaxc_without_a_voucher_is_fetched_again() {
        let dir = std::env::temp_dir().join(format!("bookworm-voucher-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let book = dir.join("B000000001_T-AAX_44_128.aaxc");
        fs::write(&book, "x").unwrap();
        assert_eq!(already_there(&dir, "B000000001"), None);
        fs::write(book.with_extension("voucher"), "not json").unwrap();
        assert_eq!(already_there(&dir, "B000000001"), None);
        fs::write(book.with_extension("voucher"), "{}").unwrap();
        assert_eq!(already_there(&dir, "B000000001"), Some(book));
        fs::write(dir.join("B000000002_T-LC_64.aax"), "x").unwrap();
        assert!(already_there(&dir, "B000000002").is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_bookmarks_and_clips_from_the_sidecar() {
        let json = json!({"payload": {"records": [
            {"type": "audible.clip", "startPosition": "65000", "endPosition": "90500",
             "creationTime": "2026-01-02 03:04:05.0", "metadata": {"note": "good bit", "title": "Clip"}},
            {"type": "audible.last_heard", "startPosition": "1"},
            {"type": "audible.bookmark", "startPosition": "1000", "creationTime": "x"},
        ]}});
        let list = parse_annotations(&json);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].kind, list[0].start, list[0].end), ("bookmark", 1.0, None));
        assert_eq!(
            (list[1].kind, list[1].end, list[1].note.as_str()),
            ("clip", Some(90.5), "good bit")
        );
    }

    #[test]
    fn numbers_added_accounts() {
        assert_eq!(account_number(Path::new("/x/bookworm-account-12.sealed")), Some(12));
        assert_eq!(account_number(Path::new("bookworm-account-3.json")), Some(3));
        assert_eq!(account_number(Path::new("bookworm-account-x.json")), None);
        assert_eq!(account_number(Path::new("audible.json")), None);
    }

    #[test]
    fn sealed_sign_in_round_trips_and_rejects_tampering() {
        let key = [7u8; 32];
        let sealed = seal(&key, b"{\"adp_token\":\"x\"}").unwrap();
        assert!(sealed.starts_with(SEALED));
        assert_eq!(open(&key, &sealed).unwrap(), b"{\"adp_token\":\"x\"}");
        assert!(open(&[8u8; 32], &sealed).is_err());
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert!(open(&key, &bent).is_err());
        assert!(open(&key, &sealed[..SEALED.len() + 4]).is_err());
    }

    #[test]
    fn timestamps_match_pythons_format() {
        let t = UNIX_EPOCH + Duration::from_micros(1_764_961_262_123_456);
        assert_eq!(timestamp(t), "2025-12-05T19:01:02.123456+00:00Z");
        assert_eq!(
            timestamp(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "2000-02-29T00:00:00.000000+00:00Z"
        );
    }

    #[test]
    fn client_id_is_hex_of_serial_and_device_type() {
        assert_eq!(client_id("ab"), "616223413243 5a4a5a474c4b324a4a564d".replace(' ', ""));
    }

    #[test]
    fn sign_in_address_carries_the_pkce_challenge() {
        let pending = start_sign_in("uk").unwrap();
        assert!(pending.url.starts_with("https://www.amazon.co.uk/ap/signin?"));
        assert!(pending.url.contains("marketPlaceId=A2I9A3Q2GNFNGQ"));
        assert_eq!(pending.serial.len(), 40);
        let challenge = B64URL.encode(ring::digest::digest(&ring::digest::SHA256, pending.verifier.as_bytes()));
        assert!(pending.url.contains(&format!("openid.oa2.code_challenge={challenge}")));
        assert!(start_sign_in("xx").is_err());
    }

    #[test]
    fn finds_the_code_in_the_landing_address() {
        let url = "https://www.amazon.com/ap/maplanding?openid.oa2.authorization_code=ANxyz-123&openid.mode=id_res";
        assert_eq!(code_from(url).unwrap(), "ANxyz-123");
        assert!(code_from("https://www.amazon.com/ap/maplanding?x=1").is_err());
        assert_eq!(
            code_from("https://x/?openid.oa2.authorization_code=ANxyz-123#top").unwrap(),
            "ANxyz-123"
        );
        assert!(code_from("https://x/?openid.oa2.authorization_code=a\"b").is_err());
    }

    #[test]
    fn the_window_catches_only_the_real_landing_page() {
        let pending = start_sign_in("uk").unwrap();
        assert!(is_sign_in_page(&pending.url));
        assert!(
            !is_landing(&pending.url),
            "the sign-in page names maplanding in its query; that is no landing"
        );
        assert!(is_landing(
            "https://www.amazon.co.uk/ap/maplanding?openid.oa2.authorization_code=ANxyz&x=1"
        ));
        for not in [
            "https://www.amazon.com/ap/maplanding?x=1",
            "http://www.amazon.com/ap/maplanding?openid.oa2.authorization_code=ANxyz",
            "https://www.amazon.com.evil.example/ap/maplanding?openid.oa2.authorization_code=ANxyz",
            "https://evil.example/www.amazon.com/ap/maplanding?openid.oa2.authorization_code=ANxyz",
            "https://www.amazon.com/ap/maplanding/x?openid.oa2.authorization_code=ANxyz",
            "https://www.amazon./ap/maplanding?openid.oa2.authorization_code=ANxyz",
        ] {
            assert!(!is_landing(not), "{not}");
        }
        assert!(!is_sign_in_page("https://www.amazon.com.evil.example/ap/signin?x"));
        assert!(!is_sign_in_page("file:///etc/passwd"));
    }

    #[test]
    fn reads_activation_bytes_from_the_blob() {
        let mut blob = b"group_id=1 ".to_vec();
        let mut tail = vec![0u8; 0x238];
        tail[..4].copy_from_slice(&0x1a2b_3c4du32.to_le_bytes());
        blob.extend(tail);
        assert_eq!(activation_from_blob(&blob).unwrap(), "1a2b3c4d");
        assert!(activation_from_blob(b"BAD_LOGIN").is_err());
    }

    /// Both expected values come from the Python audible library, run on the same inputs.
    #[test]
    fn signs_and_unlocks_exactly_like_the_reference() {
        let der = include_bytes!("../tests/fixtures/throwaway-test-key.der");
        let key = signature::RsaKeyPair::from_der(der).unwrap();
        let data = "GET\n/1.0/library?num_results=1\n2025-12-05T19:01:02.123456+00:00Z\n\nADPTOKEN";
        let mut sig = vec![0; key.public().modulus_len()];
        key.sign(
            &signature::RSA_PKCS1_SHA256,
            &ring::rand::SystemRandom::new(),
            data.as_bytes(),
            &mut sig,
        )
        .unwrap();
        assert_eq!(
            B64.encode(sig),
            "PUvjOXDLXjG659QL5mxnmiVJqzjV2kxldabt1/S9Fg6gVtiJtEZvTN4X6LYOWJOQYFqXr1YH0za8dvTUeW7YHG4429eA53hgqw+oJ0CRpqJrvRpHshFo6b9onYuYZU3ACCo6wJ3oqAik8rTcm/UBmFHPY3ZUzyqHtMvLIiPgGG0qxAuaR3AR4dlLdj/kiwA1BOGiJHKYxOJ0n9nehqUPBIbe+Kfmz1HPNL2N9MrD8DlgCkeKNwgtyCdYdsG7dOTEN8KXMfrABuZ093hnicVufz3OyKXzNitV/azjf6RyTjJJJ0YTAzD9ag70g8C8opYKfdHrc1O9pN7+ry/zFPhadA=="
        );
        let voucher = "mO8T/Wx9+jxzg9c/v8mm7qMUFvEl/NKx5yZyuHA/PPYYt/FsnlX5Cpj3oTuCs8t8Np6cWtCfuor7zO3pwkB91S7Xx55jekRs1F37zceG+D31pxR0U8dyUE6h2g8r3TTdfoyUximGJYKXKaLYDKW8XQ==";
        let (key, iv) = decrypt_voucher(
            "A2CZJZGLK2JJVM",
            "SERIAL123",
            "amzn1.account.TEST",
            "B0TESTASIN",
            voucher,
        )
        .unwrap();
        assert_eq!(key, "00112233445566778899aabbccddeeff");
        assert_eq!(iv, "ffeeddccbbaa99887766554433221100");
        assert!(decrypt_voucher("A2CZJZGLK2JJVM", "OTHER", "amzn1.account.TEST", "B0TESTASIN", voucher).is_err());
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(
            query(&[("a b", "x/y&z"), ("k", "Audible,iPhone")]),
            "a%20b=x%2Fy%26z&k=Audible%2CiPhone"
        );
    }

    #[test]
    fn picks_the_best_aax_codec() {
        let item = json!({"available_codecs": [
            {"name": "aax_22_32", "enhanced_codec": "LC_32_22050_stereo"},
            {"name": "aax_44_128", "enhanced_codec": "LC_128_44100_stereo"},
            {"name": "mp4_22_64", "enhanced_codec": "x"}]});
        assert_eq!(best_codec(&item).as_deref(), Some("LC_128_44100_stereo"));
    }
}
