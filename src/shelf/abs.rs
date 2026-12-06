//! Telling an Audiobookshelf server to pick up newly freed books.
use crate::Result;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
pub struct Server {
    pub url: String,
    pub token: String,
    pub library: String,
}

impl Server {
    pub fn ready(&self) -> bool {
        !self.url.is_empty() && !self.token.is_empty() && !self.library.is_empty()
    }

    fn base(&self) -> Result<String> {
        let url = self.url.trim().trim_end_matches('/');
        if url.starts_with("http://") || url.starts_with("https://") {
            Ok(url.to_owned())
        } else {
            Err("the server address should start with http:// or https://".into())
        }
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.token.trim())
    }

    /// The server's book libraries, as (id, name).
    pub fn libraries(&self) -> Result<Vec<(String, String)>> {
        let url = format!("{}/api/libraries", self.base()?);
        let mut reply = ureq::get(&url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .header("Authorization", &self.auth())
            .call()
            .map_err(|e| format!("Audiobookshelf: {e}"))?;
        let text = reply.body_mut().read_to_string().map_err(|e| e.to_string())?;
        let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let list = json["libraries"].as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(list
            .iter()
            .filter(|l| l["mediaType"].as_str() != Some("podcast"))
            .filter_map(|l| Some((l["id"].as_str()?.to_owned(), l["name"].as_str()?.to_owned())))
            .collect())
    }

    /// Asks the server to rescan the chosen library.
    pub fn scan(&self) -> Result<()> {
        let id = &self.library;
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("odd library id".into());
        }
        let url = format!("{}/api/libraries/{id}/scan", self.base()?);
        ureq::post(&url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .header("Authorization", &self.auth())
            .send_empty()
            .map_err(|e| format!("Audiobookshelf: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    /// A pretend Audiobookshelf that answers two requests and reports what it saw.
    fn fake_server() -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let body = r#"{"libraries":[{"id":"lib_1","name":"Audiobooks","mediaType":"book"},{"id":"pod","name":"Pods","mediaType":"podcast"}]}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).unwrap();
                seen.push(request);
            }
            seen
        });
        (url, handle)
    }

    #[test]
    fn lists_libraries_and_scans() {
        let (url, server) = fake_server();
        let shelf = Server {
            url: format!("{url}/"),
            token: "secret".into(),
            library: "lib_1".into(),
        };
        assert_eq!(shelf.libraries().unwrap(), vec![("lib_1".into(), "Audiobooks".into())]);
        shelf.scan().unwrap();
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /api/libraries "));
        assert!(seen[1].starts_with("POST /api/libraries/lib_1/scan "));
        assert!(
            seen.iter()
                .all(|r| r.to_lowercase().contains("authorization: bearer secret"))
        );
    }

    #[test]
    fn refuses_bad_addresses() {
        let shelf = Server {
            url: "file:///etc".into(),
            token: "t".into(),
            library: "../x".into(),
        };
        assert!(shelf.libraries().is_err());
        assert!(shelf.scan().is_err());
    }
}
