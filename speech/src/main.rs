//! Persian speech to text on this computer, for FarsiYar. A program of its own since tinyasr is GPL
//! and FarsiYar is MIT.
//!
//! `farsiyar-speech FOLDER [live]`: FOLDER has the model files; standard input is 16 kHz mono i16 sound.
//! Prints the text at the end of the sound. With `live` every line is the whole text heard so far and
//! the last line is the final one.
#![windows_subsystem = "windows"] // no console window
use std::io::{Read, stdin};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Instant;

use tinyasr::{DEFAULT_BEAM, Event, Models, Options, Session, Transcription, Word};

const LANGUAGE: &str = "fa";
const WAITING: usize = 2;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let live = args.get(1).is_some_and(|a| a == "live");
    if let Err(e) = run(Path::new(args.first().map_or("", |a| a)), live) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run(folder: &Path, live: bool) -> Result<(), String> {
    let sound = listen(); // first, so that the sound is taken while the model loads
    let mut models = Models::load_file(folder.join("fa.tzf"), folder.join("silero_vad.onnx"))?;
    models.set_threads(
        thread::available_parallelism()
            .map_or(1, |n| n.get() / 2)
            .clamp(1, 4),
    );
    if live {
        return write_live(&models, &sound);
    }
    let mut job = Transcription::new(&models, LANGUAGE, DEFAULT_BEAM)?;
    sound.iter().for_each(|part| job.push(&part));
    job.finish();
    println!("{}", words(job.flatten()).join(" "));
    Ok(())
}

/// The sound of standard input; a thread reads it so that the sender never waits.
fn listen() -> Receiver<Vec<f32>> {
    let (sender, sound) = channel();
    thread::spawn(move || {
        let (mut buffer, mut kept) = ([0; 8192], 0);
        while let Ok(read @ 1..) = stdin().read(&mut buffer[kept..]) {
            let (samples, half) = buffer[..kept + read].as_chunks::<2>();
            let part = samples
                .iter()
                .map(|s| i16::from_le_bytes(*s) as f32 / 32768.);
            if sender.send(part.collect()).is_err() {
                break;
            }
            kept = half.len();
            if let [byte] = *half {
                buffer[0] = byte;
            }
        }
    });
    sound
}

fn write_live(models: &Models, sound: &Receiver<Vec<f32>>) -> Result<(), String> {
    let start = Instant::now();
    let options = Options {
        clock: Some(Box::new(move || start.elapsed().as_secs_f64())),
        ..Default::default()
    };
    let mut session = Session::new(models, LANGUAGE, options)?;
    let mut draft = Draft::default();
    while let Ok(mut part) = sound.recv() {
        part.extend(sound.try_iter().flatten());
        if let Some(text) = draft.hear(session.push(&part)) {
            println!("{text}");
        }
    }
    draft.hear(session.finish());
    println!("{}", draft.done.join(" "));
    Ok(())
}

fn words(list: impl IntoIterator<Item = Word>) -> Vec<String> {
    list.into_iter().map(|w| w.text).collect()
}

/// A word without the punctuation after it, which changes most while a sentence goes on.
fn bare(word: &str) -> &str {
    word.trim_end_matches(['.', '،', ',', '؟', '?', '!', ':', '؛', ';'])
}

/// The number of words that two texts have in common from their start.
fn agreed(a: &[String], b: &[String]) -> usize {
    a.iter()
        .zip(b)
        .take_while(|(a, b)| bare(a) == bare(b))
        .count()
}

/// Turns what the model hears into a text that seldom changes. The model rewrites the open sentence
/// about three times a second; a word is shown when it was heard twice in a row, and shown words are
/// corrected when their sentence ends, or sooner if more than `WAITING` new words wait for that.
#[derive(Default)]
struct Draft {
    /// The words of the ended sentences
    done: Vec<String>,
    shown: Vec<String>,
    /// The open sentence as it was heard last
    open: Vec<String>,
}

impl Draft {
    /// The new text, if it changed.
    fn hear(&mut self, events: Vec<Event>) -> Option<String> {
        let (mut ended, mut open) = (false, None);
        for event in events {
            match event {
                Event::Commit(list) => {
                    self.done.extend(words(list));
                    (ended, open) = (true, Some(vec![]));
                }
                Event::Partial { open: list, tail } => {
                    open = Some(words(list.into_iter().chain(tail)));
                }
                _ => {}
            }
        }
        let open = open?;
        let sure = self.done.len() + agreed(&open, &self.open);
        let mut all = [self.done.as_slice(), &open].concat();
        self.open = open;
        if ended {
            all.truncate(self.shown.len().max(self.done.len()));
        } else {
            let shown = self.shown.len();
            let same = agreed(&all, &self.shown) == shown;
            if sure <= shown + if same { 0 } else { WAITING } {
                return None;
            }
            all.truncate(sure);
            if same {
                // new punctuation of the shown words waits, too
                all[..shown].clone_from_slice(&self.shown);
            }
        }
        if all.len() > self.done.len()
            && let Some(last) = all.last_mut()
        {
            last.truncate(bare(last).len());
        }
        self.shown = all;
        Some(self.shown.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(text: &str) -> Vec<Word> {
        let word = |text: &str| Word {
            text: text.into(),
            start: 0.,
            end: 0.,
            join: false,
        };
        text.split_whitespace().map(word).collect()
    }

    fn partial(text: &str) -> Event {
        Event::Partial {
            open: heard(text),
            tail: vec![],
        }
    }

    #[test]
    fn a_word_is_shown_when_heard_twice_and_corrected_at_the_end_of_its_sentence() {
        let mut draft = Draft::default();
        let mut hear = |events| draft.hear(events);
        assert_eq!(hear(vec![partial("حجم.")]), None);
        assert_eq!(hear(vec![partial("حجم اینترنت")]).unwrap(), "حجم");
        assert_eq!(hear(vec![partial("حجم اینترنت.")]).unwrap(), "حجم اینترنت");
        assert_eq!(hear(vec![partial("حجم، اینترنت تموم")]), None);
        // a shown word is heard otherwise: nothing changes before the end of the sentence
        assert_eq!(hear(vec![partial("حجمِ اینترنت تموم شد")]), None);
        assert_eq!(hear(vec![partial("حجمِ اینترنت تموم شد")]), None);
        // unless three new words wait
        let longer = "حجمِ اینترنت تموم شده و نمی‌دونید";
        hear(vec![partial(longer)]);
        assert_eq!(hear(vec![partial(longer)]).unwrap(), longer);
        let end = Event::Commit(heard("حجم، اینترنت تمام شد."));
        assert_eq!(
            hear(vec![end, partial("بعد از این")]).unwrap(),
            "حجم، اینترنت تمام شد. بعد از"
        );
    }

    #[test]
    fn shown_words_after_the_ended_sentence_stay() {
        let mut draft = Draft::default();
        draft.hear(vec![partial("یک دو سه")]);
        draft.hear(vec![partial("یک دو سه")]);
        let end = vec![Event::Commit(heard("یک دو.")), partial("سه چهار")];
        assert_eq!(draft.hear(end).unwrap(), "یک دو. سه");
        assert_eq!(
            draft.hear(vec![Event::Commit(heard("سه چهار."))]).unwrap(),
            "یک دو. سه چهار."
        );
    }
}
