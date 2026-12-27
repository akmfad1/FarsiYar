//! Hormouz API (OpenAI-compatible) and the releases on GitHub. The calls block.
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::Client;
use serde_json::Value;

const RELEASE_URL: &str = "https://api.github.com/repos/akmfad1/FarsiYar/releases/latest";

fn client(seconds: u64) -> reqwest::Result<Client> {
    Client::builder()
        .user_agent("FarsiYar") // GitHub refuses requests without one
        .timeout(Duration::from_secs(seconds))
        .build()
}

fn explain(error: reqwest::Error) -> String {
    if error.is_connect() {
        "به سرور وصل نشد (اینترنت یا دیوار آتش)".into()
    } else {
        error.without_url().to_string()
    }
}

/// Free call (model list) to validate the address and key.
pub fn check_connection(base: &str, key: &str) -> Result<String, String> {
    let get = || {
        client(20)?
            .get(format!("{base}/models"))
            .bearer_auth(key)
            .send()
    };
    let reply = get().map_err(explain)?;
    if reply.status() == StatusCode::UNAUTHORIZED {
        return Err("کلید API نادرست است".into());
    }
    let read = || reply.error_for_status()?.json::<Value>();
    let data = read().map_err(explain)?;
    let models = data
        .get("data")
        .unwrap_or(&data)
        .as_array()
        .map_or(0, Vec::len);
    Ok(format!("اتصال برقرار است ({models} مدل)"))
}

fn version(text: &str) -> Vec<u32> {
    let release = text.trim_start_matches('v').split('-').next().unwrap();
    release.split('.').filter_map(|n| n.parse().ok()).collect()
}

/// (version, page address) of a GitHub release newer than this one, else None.
pub fn new_release() -> reqwest::Result<Option<(String, String)>> {
    let reply = client(10)?.get(RELEASE_URL).send()?;
    if reply.status() == StatusCode::NOT_FOUND {
        return Ok(None); // nothing released yet
    }
    let data: Value = reply.error_for_status()?.json()?;
    let text = |key: &str| data[key].as_str().unwrap_or_default().to_string();
    let tag = text("tag_name");
    let newer = version(&tag) > version(env!("CARGO_PKG_VERSION"));
    Ok(newer.then(|| (tag.trim_start_matches('v').into(), text("html_url"))))
}

#[cfg(test)]
mod tests {
    use super::{check_connection, version};
    use std::io::{Read, Write};

    /// The answer of a server on this computer that replies once.
    fn answer(status: &str, body: &str) -> Result<String, String> {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let served = std::thread::spawn(move || {
            let mut stream = server.accept().unwrap().0;
            let mut request = [0; 2048];
            let n = stream.read(&mut request).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..n]).to_lowercase()
        });
        let result = check_connection(&base, "k1");
        let request = served.join().unwrap();
        assert!(request.starts_with("get /models") && request.contains("bearer k1"));
        result
    }

    #[test]
    fn the_connection_check_tells_a_wrong_key_from_a_good_one() {
        let good = answer("200 OK", r#"{"data": [{"id": "a"}, {"id": "b"}]}"#);
        assert_eq!(good.unwrap(), "اتصال برقرار است (2 مدل)");
        assert_eq!(
            answer("401 Unauthorized", "").unwrap_err(),
            "کلید API نادرست است"
        );
        assert!(answer("500 Oops", "").is_err());
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert!(version("v1.10.0") > version("1.9.3"));
        assert_eq!(version("2.0.0-dev"), version("v2.0.0"));
    }
}
