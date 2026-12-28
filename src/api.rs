//! Hormouz API (OpenAI-compatible) and the releases on GitHub. The calls block.
use std::time::Duration;

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use serde_json::{Value, json};

use crate::config::Config;

const RELEASE_URL: &str = "https://api.github.com/repos/akmfad1/FarsiYar/releases/latest";

pub(crate) fn client(seconds: u64) -> reqwest::Result<Client> {
    Client::builder()
        .user_agent("FarsiYar") // GitHub refuses requests without one
        .timeout(Duration::from_secs(seconds))
        .build()
}

pub(crate) fn explain(error: reqwest::Error) -> String {
    if error.is_connect() {
        "به سرور وصل نشد (اینترنت یا دیوار آتش)".into()
    } else {
        error.without_url().to_string()
    }
}

/// A call to the API of the settings; an answer that is not good becomes an error with its text.
fn post(cfg: &Config, path: &str, seconds: u64, body: &Value) -> Result<Response, String> {
    let send = || {
        client(seconds)?
            .post(format!("{}/{path}", cfg.api_base))
            .bearer_auth(&cfg.api_key)
            .json(body)
            .send()
    };
    let reply = send().map_err(explain)?;
    let status = reply.status();
    if status.is_success() {
        return Ok(reply);
    }
    let text: String = reply.text().unwrap_or_default().chars().take(200).collect();
    Err(format!("HTTP {}: {text}", status.as_u16()))
}

/// Speech to text.
pub fn transcribe(cfg: &Config, wav: &[u8]) -> Result<String, String> {
    let mut body = json!({
        "model": cfg.model,
        "input_audio": {"data": BASE64_STANDARD.encode(wav), "format": "wav"},
    });
    if !cfg.language.is_empty() {
        body["language"] = json!(cfg.language);
    }
    let reply: Value = post(cfg, "audio/transcriptions", 120, &body)?
        .json()
        .map_err(explain)?;
    Ok(without_tags(reply["text"].as_str().unwrap_or_default()))
}

/// Drops the names of sounds, such as "[صدای محیط]".
fn without_tags(mut text: &str) -> String {
    let mut out = String::new();
    while let Some((before, rest)) = text.split_once('[')
        && let Some((_, after)) = rest.split_once(']')
    {
        out.push_str(before);
        text = after;
    }
    (out + text).trim().into()
}

/// The answer of a model; `user` is a text or a list of parts (text, image_url).
pub fn chat(
    cfg: &Config,
    model: &str,
    system: &str,
    user: impl Into<Value>,
    max_tokens: u32,
    seconds: u64,
) -> Result<String, String> {
    let body = json!({
        "model": model, "temperature": 0, "max_tokens": max_tokens,
        "messages": [{"role": "system", "content": system},
                     {"role": "user", "content": user.into()}],
    });
    let reply: Value = post(cfg, "chat/completions", seconds, &body)?
        .json()
        .map_err(explain)?;
    let message = reply["choices"][0].get("message");
    let text = message.ok_or("پاسخ سرویس کامل نبود")?["content"].as_str();
    Ok(text.unwrap_or_default().trim().into())
}

pub fn image_part(png: &[u8]) -> Value {
    let url = format!("data:image/png;base64,{}", BASE64_STANDARD.encode(png));
    json!({"type": "image_url", "image_url": {"url": url}})
}

const FIX_PROMPT: &str = "You fix Persian speech-to-text output. Some Persian words (often \
    loanwords) came out in Latin letters. Rewrite every Latin-letter word in Persian script, the \
    way a Persian speaker says and writes it (e.g. Test -> تست, type -> تایپ, Python -> پایتون). \
    Do not change, add, translate or remove anything else. Reply with the corrected text only.";

/// Rewrites Latin words in Persian script; the text stays as it is if anything fails.
pub fn to_persian_script(cfg: &Config, text: String) -> String {
    let latin = text.contains(|c: char| c.is_ascii_alphabetic());
    if !cfg.fix_latin || cfg.fix_model.is_empty() || !latin {
        return text;
    }
    match chat(cfg, &cfg.fix_model, FIX_PROMPT, text.as_str(), 1500, 30) {
        Ok(fixed) if !fixed.is_empty() => fixed,
        Ok(_) => text,
        Err(e) => {
            eprintln!("persian-script fix failed: {e}");
            text
        }
    }
}

const SPELL_PROMPT: &str = "The user's text was typed quickly and may have typos. Fix only \
    spelling mistakes and typos: missing, extra, swapped or wrong letters, and a missing letter or \
    verb ending that the context makes obvious (e.g. 'چه پینهادی دار؟' -> 'چه پیشنهادی داری؟'). If \
    it is Persian, also use the half-space (ZWNJ) where needed, Persian ی and ک, and Persian \
    punctuation (، ؛ ؟). Do not change correct words; do not rephrase, reorder, translate or add \
    anything. Reply with the corrected text only.";

pub fn fix_spelling(cfg: &Config, text: &str) -> Result<String, String> {
    chat(cfg, &cfg.fix_model, SPELL_PROMPT, text, 1500, 30)
}

/// Text to speech (MP3); the models read Persian and English.
pub fn speech(cfg: &Config, text: &str) -> Result<Vec<u8>, String> {
    let body = json!({
        "model": cfg.tts_model, "input": text, "voice": "alloy", "response_format": "mp3",
    });
    let reply = post(cfg, "audio/speech", 60, &body)?;
    Ok(reply.bytes().map_err(explain)?.into())
}

/// Unofficial free endpoint; the text goes in the body, not in the address.
pub fn translate_google(text: &str, target: &str) -> Result<String, String> {
    let get = || {
        client(15)?
            .post("https://translate.googleapis.com/translate_a/single")
            .query(&[
                ("client", "gtx"),
                ("sl", "auto"),
                ("tl", target),
                ("dt", "t"),
            ])
            .form(&[("q", text)])
            .send()?
            .error_for_status()?
            .json::<Value>()
    };
    Ok(google_text(&get().map_err(explain)?))
}

/// The answer is [[[translated part, source part, ..], ..], ..].
fn google_text(reply: &Value) -> String {
    let parts = reply[0].as_array().into_iter().flatten();
    let text: String = parts.filter_map(|part| part[0].as_str()).collect();
    text.trim().into()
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

/// The version and the address of its file.
pub type Release = (String, String);

/// A GitHub release newer than this one, else None.
pub fn new_release() -> reqwest::Result<Option<Release>> {
    let reply = client(10)?.get(RELEASE_URL).send()?;
    if reply.status() == StatusCode::NOT_FOUND {
        return Ok(None); // nothing released yet
    }
    // the installer leaves its uninstall.exe next to the program
    let installed =
        std::env::current_exe().is_ok_and(|exe| exe.with_file_name("uninstall.exe").exists());
    let file = if installed { "-setup.exe" } else { ".zip" };
    Ok(newer(&reply.error_for_status()?.json()?, file))
}

/// The page of the release stands in for a file that is not there.
fn newer(release: &Value, file: &str) -> Option<Release> {
    let tag = release["tag_name"].as_str()?;
    let asset = release["assets"].as_array().and_then(|files| {
        let mut links = files
            .iter()
            .filter_map(|f| f["browser_download_url"].as_str());
        links.find(|link| link.ends_with(file))
    });
    let link = asset.or(release["html_url"].as_str())?;
    (version(tag) > version(env!("CARGO_PKG_VERSION")))
        .then(|| (tag.trim_start_matches('v').into(), link.into()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread::{JoinHandle, spawn};

    /// A server on this computer that gives these answers, one per request: the settings to reach
    /// it, and then the requests it got.
    pub fn server(answers: &[(&str, &str)]) -> (Config, JoinHandle<Vec<String>>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = Config {
            api_base: format!("http://{}", server.local_addr().unwrap()),
            api_key: "k1".into(),
            ..Config::default()
        };
        let replies: Vec<_> = answers
            .iter()
            .map(|(status, body)| {
                let length = body.len();
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
            })
            .collect();
        let served = spawn(move || {
            let serve = |reply: String| {
                let mut stream = BufReader::new(server.accept().unwrap().0);
                let (mut request, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    stream.read_line(&mut line).unwrap();
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                    request += &line;
                }
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                stream.get_mut().write_all(reply.as_bytes()).unwrap();
                request + &String::from_utf8(body).unwrap()
            };
            replies.into_iter().map(serve).collect()
        });
        (cfg, served)
    }

    /// A chat answer with this text.
    pub fn said(text: &str) -> String {
        json!({"choices": [{"message": {"content": text}}]}).to_string()
    }

    #[test]
    fn an_answer_without_a_message_is_an_error() {
        let (cfg, served) = server(&[
            ("200 OK", &said(" ok ")),
            ("200 OK", r#"{"error": "busy"}"#),
        ]);
        let ask = || chat(&cfg, "m", "s", "u", 9, 5);
        assert_eq!(ask().unwrap(), "ok");
        assert!(ask().is_err());
        served.join().unwrap();
    }

    #[test]
    fn the_connection_check_tells_a_wrong_key_from_a_good_one() {
        let (cfg, served) = server(&[
            ("200 OK", r#"{"data": [{"id": "a"}, {"id": "b"}]}"#),
            ("401 Unauthorized", ""),
            ("500 Oops", ""),
        ]);
        let check = || check_connection(&cfg.api_base, &cfg.api_key);
        assert_eq!(check().unwrap(), "اتصال برقرار است (2 مدل)");
        assert_eq!(check().unwrap_err(), "کلید API نادرست است");
        assert!(check().is_err());
        let request = served.join().unwrap()[0].to_lowercase();
        assert!(request.starts_with("get /models") && request.contains("bearer k1"));
    }

    #[test]
    fn speech_becomes_persian_text() {
        let (cfg, served) = server(&[
            (
                "200 OK",
                r#"{"text": "[صدای محیط] این یک Test است [خنده]"}"#,
            ),
            ("200 OK", &said("این یک تست است")),
            ("402 Payment Required", "no credit"),
        ]);
        let text = transcribe(&cfg, b"wav").unwrap();
        assert_eq!(text, "این یک Test است");
        assert_eq!(to_persian_script(&cfg, text), "این یک تست است");
        assert_eq!(transcribe(&cfg, b"").unwrap_err(), "HTTP 402: no credit");
        let requests = served.join().unwrap();
        assert!(requests[0].starts_with("POST /audio/transcriptions"));
        assert!(
            requests[0].contains(r#""data":"d2F2""#) && requests[0].contains(r#""language":"fa""#)
        );
        assert!(requests[1].starts_with("POST /chat/completions"));
        // no server any more, and nothing to ask for a text without Latin letters
        assert_eq!(to_persian_script(&cfg, "a".into()), "a");
        assert_eq!(to_persian_script(&cfg, "سلام".into()), "سلام");
    }

    #[test]
    fn an_open_bracket_is_not_a_tag() {
        assert_eq!(without_tags("a [b] c [d"), "a  c [d");
    }

    #[test]
    fn the_parts_of_a_google_answer_are_joined() {
        let reply = json!([
            [["Hello. ", "سلام. "], ["Bye", "خداحافظ"], [null, null]],
            null,
            "fa"
        ]);
        assert_eq!(google_text(&reply), "Hello. Bye");
        assert_eq!(google_text(&json!({})), "");
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert!(version("v1.10.0") > version("1.9.3"));
        assert_eq!(version("2.0.0-dev"), version("v2.0.0"));
    }

    #[test]
    fn a_new_release_is_downloaded_straight_from_its_file() {
        let files =
            json!([{"browser_download_url": "f-setup.exe"}, {"browser_download_url": "f.zip"}]);
        let new = json!({"tag_name": "v999.0.0", "html_url": "page", "assets": files});
        for (file, link) in [(".zip", "f.zip"), ("-setup.exe", "f-setup.exe")] {
            assert_eq!(newer(&new, file), Some(("999.0.0".into(), link.into())));
        }
        let bare = json!({"tag_name": "v999.0.0", "html_url": "page", "assets": []});
        assert_eq!(
            newer(&bare, ".zip"),
            Some(("999.0.0".into(), "page".into()))
        );
        assert_eq!(
            newer(&json!({"tag_name": "v0.1.0", "html_url": "page"}), ".zip"),
            None
        );
    }
}
