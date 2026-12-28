//! Persian speech to text on this computer: the files of the model and the helper program
//! farsiyar-speech (folder `speech`).
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::{fs, io};

use flate2::read::GzDecoder;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::api::{client, explain};

/// The name of the model in the settings
pub const MODEL: &str = "local/tinyasr-fa";
const FILES: [&str; 2] = ["silero_vad.onnx", "fa.tzf"];
const SOURCE: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/\
    7a22af6ecb5b28aab96afb92be6b528b079a4d7d/models";

fn beside_program(name: &str) -> PathBuf {
    std::env::current_exe()
        .unwrap_or_default()
        .with_file_name(name)
}

/// The files of the model are here.
pub fn ready() -> bool {
    let folder = beside_program("models");
    FILES.iter().all(|name| folder.join(name).exists())
}

/// Downloads the files of the model (36 MB).
pub fn download() -> Result<(), String> {
    download_from(SOURCE, &beside_program("models"))
}

fn download_from(source: &str, folder: &Path) -> Result<(), String> {
    let failed = |e: io::Error| e.to_string();
    fs::create_dir_all(folder).map_err(failed)?;
    for name in FILES {
        let reply = client(1800)
            .and_then(|c| {
                c.get(format!("{source}/{name}.gz"))
                    .send()?
                    .error_for_status()
            })
            .map_err(explain)?;
        // a file with its real name is always complete
        let part = folder.join(format!("{name}.part"));
        let mut file = fs::File::create(&part).map_err(failed)?;
        io::copy(&mut GzDecoder::new(reply), &mut file).map_err(failed)?;
        drop(file);
        fs::rename(&part, folder.join(name)).map_err(failed)?;
    }
    Ok(())
}

/// The running helper program.
pub struct Listener(Child);

impl Listener {
    /// The sound goes to the returned input (see `send`); dropping it ends the text.
    pub fn start(live: bool) -> Result<(Self, ChildStdin), String> {
        let mut child = Command::new(beside_program("farsiyar-speech.exe"))
            .arg(beside_program("models"))
            .args(live.then_some("live"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map_err(|e| format!("farsiyar-speech.exe اجرا نشد: {e}"))?;
        let input = child.stdin.take().unwrap();
        Ok((Listener(child), input))
    }

    /// Calls `show` with the whole text whenever it changes, until the sound ends; returns the last one.
    pub fn read(mut self, mut show: impl FnMut(&str)) -> Result<String, String> {
        let mut text = String::new();
        for line in BufReader::new(self.0.stdout.take().unwrap()).lines() {
            text = line.map_err(|e| e.to_string())?;
            show(&text);
        }
        let mut error = String::new();
        _ = self.0.stderr.take().unwrap().read_to_string(&mut error);
        match self.0.wait() {
            Ok(status) if status.success() => Ok(text),
            _ => Err(format!("مدل محلی: {}", error.trim())),
        }
    }
}

pub fn send(input: &mut ChildStdin, samples: &[i16]) {
    let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    _ = input.write_all(&bytes); // `read` reports why the helper ended
}

pub fn transcribe(samples: &[i16]) -> Result<String, String> {
    let (listener, mut input) = Listener::start(false)?;
    send(&mut input, samples);
    drop(input);
    listener.read(|_| {})
}

/// The text that live typing wrote into another program, to change it with as few keys as possible.
#[derive(Default)]
pub struct Typed {
    text: String,
    /// So many characters from the start may not be deleted any more
    kept: usize,
}

impl Typed {
    /// The user typed, clicked or changed the window: the caret may be anywhere, so nothing written
    /// until now is touched again.
    pub fn keep(&mut self) {
        self.kept = self.text.chars().count();
    }

    /// The number of characters to delete and the text to write after that.
    pub fn change(&mut self, text: &str) -> (usize, String) {
        let same = self
            .text
            .chars()
            .zip(text.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let keys = if same >= self.kept {
            let delete = self.text.chars().count() - same;
            (delete, text.chars().skip(same).collect())
        } else {
            let old: Vec<&str> = self.text.split_whitespace().collect();
            let new: Vec<&str> = text.split_whitespace().collect();
            self.kept = text.chars().count();
            let added = new.iter().skip(first_new_word(&old, &new));
            (0, added.map(|word| format!(" {word}")).collect())
        };
        self.text = text.into();
        keys
    }
}

/// Where the words of `new` begin that are not in `old` in some form. Corrections join and split words,
/// so one of the last old words is looked for near its place.
fn first_new_word(old: &[&str], new: &[&str]) -> usize {
    let bare = |word: &str| -> String { word.chars().filter(|c| c.is_alphanumeric()).collect() };
    let found = (0..old.len().min(4)).find_map(|back| {
        let place = old.len() - 1 - back;
        (0..=3)
            .flat_map(|far| [place.checked_sub(far), Some(place + far)])
            .flatten()
            .find(|&i| new.get(i).is_some_and(|w| bare(w) == bare(old[place])))
            .map(|i| i + 1 + back)
    });
    found.unwrap_or(old.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::server;

    #[test]
    fn live_text_changes_with_few_keys() {
        let mut typed = Typed::default();
        assert_eq!(typed.change("حجم اینترنت"), (0, "حجم اینترنت".into()));
        assert_eq!(typed.change("حجم اینترنت تموم"), (0, " تموم".into()));
        assert_eq!(typed.change("حجم اینترنت تمام شد."), (2, "ام شد.".into()));
        assert_eq!(typed.change(""), (20, "".into())); // canceled
    }

    #[test]
    fn nothing_before_a_key_of_the_user_is_deleted() {
        let mut typed = Typed::default();
        typed.change("یک دو");
        typed.keep();
        assert_eq!(typed.change("یک دو سه"), (0, " سه".into()));
        assert_eq!(typed.change("یک دو چهار"), (2, "چهار".into()));
        // a word before the key is corrected: only the new words are written
        assert_eq!(typed.change("یک، دو چهار پنج"), (0, " پنج".into()));
        typed.keep();
        // older words are joined and the last one is another: the next one is neither lost nor doubled
        assert_eq!(typed.change("یک‌دو چهار شش هفت"), (0, " هفت".into()));
        typed.keep();
        assert_eq!(typed.change(""), (0, "".into()));
    }

    #[test]
    fn a_failed_download_leaves_no_model_file() {
        let folder = std::env::temp_dir().join(format!("farsiyar-models-{}", std::process::id()));
        let (cfg, requests) = server(&[("200 OK", "not gzip")]);
        assert!(download_from(&cfg.api_base, &folder).is_err());
        assert!(!folder.join(FILES[0]).exists());
        assert!(requests.join().unwrap()[0].starts_with("GET /silero_vad.onnx.gz"));
        fs::remove_dir_all(folder).unwrap();
    }
}
