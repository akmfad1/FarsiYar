//! Translation, rewriting and reading of images with the AI models. The calls block.
use serde_json::{Value, json};

use crate::api::{chat, image_part, translate_google};
use crate::config::Config;

/// Code of Google, Persian name, name in the prompts
pub const TARGET_LANGS: [(&str, &str, &str); 11] = [
    ("fa", "فارسی", "Persian"),
    ("en", "انگلیسی", "English"),
    ("ar", "عربی", "Arabic"),
    ("de", "آلمانی", "German"),
    ("fr", "فرانسوی", "French"),
    ("es", "اسپانیایی", "Spanish"),
    ("it", "ایتالیایی", "Italian"),
    ("ru", "روسی", "Russian"),
    ("tr", "ترکی", "Turkish"),
    ("zh-CN", "چینی", "Simplified Chinese"),
    ("ja", "ژاپنی", "Japanese"),
];

const TRANSLATE_PROMPT: &str = "You are a professional translator. Translate the user's text into \
    LANG. Keep the meaning, tone, formatting and line breaks. Reply with the translation only, \
    always written in LANG: never repeat or rephrase the text in its own language, even if it is \
    full of names and technical terms.";
const DICT_PROMPT: &str = "You are a bilingual dictionary. The user gives a word or a short phrase. \
    Reply with JSON only: {\"translation\": \"<best LANG equivalent>\", \"meanings\": [{\"pos\": \
    \"<part of speech, written in LANG>\", \"items\": [\"<LANG meaning>\"]}], \"example\": \
    {\"source\": \"<short example sentence in the original language>\", \"target\": \"<its LANG \
    translation>\"}}. At most 3 parts of speech, 4 meanings each.";
const OCR_PROMPT: &str = "Read all text in the image exactly as written, keeping line breaks. Then \
    translate it into FA_TARGET if the text is Persian, otherwise into OTHER_TARGET. Reply with \
    JSON only: {\"text\": \"<text in the image>\", \"persian\": <true or false>, \"translation\": \
    \"<translation>\"}. If the image has no text, use empty strings.";

const KEEP: &str =
    " Keep the meaning, the language and the line breaks. Reply with the resulting text only.";
/// Title in the menu, instruction for the model, whether KEEP follows it
const REWRITES: [(&str, &str, bool); 5] = [
    (
        "درست‌نویسی",
        "Fix spelling, typos, grammar and punctuation of the user's text. If it is Persian, also \
         use the half-space (ZWNJ) where needed (e.g. می‌شود، کتاب‌ها), Persian ی and ک instead of \
         Arabic ي and ك, and Persian punctuation (، ؛ ؟).",
        true,
    ),
    (
        "رسمی‌تر",
        "Rewrite the user's text in a formal, polite tone.",
        true,
    ),
    (
        "دوستانه‌تر",
        "Rewrite the user's text in a warm, casual, friendly tone.",
        true,
    ),
    (
        "کوتاه‌تر",
        "Rewrite the user's text more concisely, keeping every important point.",
        true,
    ),
    (
        "فینگلیش به فارسی",
        "The user's text is Persian written in Latin letters (Finglish), e.g. 'salam khoobi?' -> \
         'سلام خوبی؟'. Write it in Persian script with correct spelling, half-spaces and \
         punctuation. Keep real English words (names, technical terms) as they are. Keep the line \
         breaks. Reply with the Persian text only.",
        false,
    ),
];

/// Mostly Persian or Arabic letters: decides the direction of a text and of its translation.
pub fn is_rtl(text: &str) -> bool {
    let count = |test: fn(&char) -> bool| text.chars().filter(test).count();
    let arabic = count(|c| ('\u{600}'..='\u{6FF}').contains(c));
    arabic > 0 && arabic >= count(char::is_ascii_alphabetic)
}

pub fn target_for(cfg: &Config, persian: bool) -> &str {
    if persian {
        &cfg.target_for_persian
    } else {
        &cfg.target_for_other
    }
}

fn prompt_name(target: &str) -> &'static str {
    let lang = TARGET_LANGS.iter().find(|lang| lang.0 == target);
    lang.unwrap_or(&TARGET_LANGS[0]).2
}

#[derive(Debug, Default, PartialEq)]
pub struct Translation {
    /// What was translated; for an image the text in it
    pub source: String,
    pub text: String,
    /// Shown to the user
    pub engine: &'static str,
    pub target: String,
    /// Part of speech and its meanings
    pub meanings: Vec<(String, Vec<String>)>,
    /// A sentence and its translation
    pub example: Option<(String, String)>,
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}

/// The JSON object in an answer; models may put ```json or words around it.
fn parse_json(text: &str) -> Result<Value, String> {
    let object = text.find('{').zip(text.rfind('}'));
    let object = object.and_then(|(start, end)| text.get(start..=end));
    serde_json::from_str(object.ok_or("no JSON in reply")?).map_err(|e| e.to_string())
}

/// A small model may give the text back in its own language. Only seen when the letters differ.
fn wrong_script(text: &str, target: &str) -> bool {
    let arabic = |c| ('\u{600}'..='\u{6FF}').contains(&c);
    matches!(target, "fa" | "ar") && text.contains(char::is_alphabetic) && !text.contains(arabic)
}

/// The AI model first, Google if it fails, answers in another language or is not chosen.
pub fn translate(cfg: &Config, text: &str, target: &str) -> Result<Translation, String> {
    if cfg.translate_engine == "llm" && !cfg.api_key.is_empty() {
        match translate_ai(cfg, text, target) {
            Ok(done) if !wrong_script(&done.text, target) => return Ok(done),
            Ok(_) => eprintln!("AI answered in another language, using Google"),
            Err(e) => eprintln!("AI translation failed, using Google: {e}"),
        }
    }
    Ok(Translation {
        source: text.into(),
        text: translate_google(text, target)?,
        engine: "Google",
        target: target.into(),
        ..Default::default()
    })
}

fn translate_ai(cfg: &Config, text: &str, target: &str) -> Result<Translation, String> {
    let (model, lang) = (&cfg.translate_model, prompt_name(target));
    let mut done = Translation {
        source: text.into(),
        engine: "هوش مصنوعی",
        target: target.into(),
        ..Default::default()
    };
    if !cfg.dictionary || text.split_whitespace().count() > 2 || text.chars().count() > 40 {
        let prompt = TRANSLATE_PROMPT.replace("LANG", lang);
        done.text = chat(cfg, model, &prompt, text, 4000, 30)?;
        return Ok(done);
    }
    let prompt = DICT_PROMPT.replace("LANG", lang);
    let word = parse_json(&chat(cfg, model, &prompt, text, 1500, 30)?)?;
    done.text = string(&word["translation"]);
    let meanings = word["meanings"].as_array().into_iter().flatten().take(3);
    done.meanings = meanings
        .map(|m| {
            let items = m["items"].as_array().into_iter().flatten();
            (string(&m["pos"]), items.map(string).collect())
        })
        .collect();
    let (from, to) = (
        string(&word["example"]["source"]),
        string(&word["example"]["target"]),
    );
    done.example = (!from.is_empty()).then_some((from, to));
    Ok(done)
}

/// Reads the text of an image (PNG) and translates it.
pub fn ocr(cfg: &Config, png: &[u8]) -> Result<Translation, String> {
    let prompt = OCR_PROMPT
        .replace("FA_TARGET", prompt_name(&cfg.target_for_persian))
        .replace("OTHER_TARGET", prompt_name(&cfg.target_for_other));
    let ask = json!([
        {"type": "text", "text": "Read and translate the text in this image."},
        image_part(png),
    ]);
    let read = parse_json(&chat(cfg, &cfg.ocr_model, &prompt, ask, 4000, 60)?)?;
    Ok(Translation {
        source: string(&read["text"]),
        text: string(&read["translation"]),
        engine: "هوش مصنوعی",
        target: target_for(cfg, read["persian"] == true).into(),
        ..Default::default()
    })
}

pub fn rewrite_titles() -> impl Iterator<Item = &'static str> {
    REWRITES.iter().map(|r| r.0)
}

/// Rewrites a text with the entry of `rewrite_titles` at this position.
pub fn rewrite(cfg: &Config, kind: usize, text: &str) -> Result<String, String> {
    let (_, prompt, keep) = REWRITES[kind];
    let prompt = format!("{prompt}{}", if keep { KEEP } else { "" });
    chat(cfg, &cfg.translate_model, &prompt, text, 4000, 30)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{said, server};

    #[test]
    fn the_direction_follows_most_letters() {
        assert!(is_rtl("سلام دنیا با API"));
        assert!(!is_rtl("Hello سلام world"));
        assert!(!is_rtl("123"));
    }

    #[test]
    fn a_long_text_is_translated_and_a_word_is_looked_up() {
        let word = "```json\n{\"translation\": \"book\", \"meanings\": [{\"pos\": \"noun\", \
            \"items\": [\"book\", \"volume\"]}], \"example\": {\"source\": \"کتاب خوب\", \
            \"target\": \"a good book\"}}\n```";
        let (cfg, served) = server(&[
            ("200 OK", &said("This is a book.")),
            ("200 OK", &said(word)),
        ]);
        let long = translate(&cfg, "این یک کتاب است.", "en").unwrap();
        assert_eq!(
            (&*long.text, long.engine),
            ("This is a book.", "هوش مصنوعی")
        );
        let word = translate(&cfg, "کتاب", "en").unwrap();
        assert_eq!((&*word.text, &*word.source), ("book", "کتاب"));
        assert_eq!(
            word.meanings,
            [("noun".into(), vec!["book".into(), "volume".into()])]
        );
        assert_eq!(
            word.example,
            Some(("کتاب خوب".into(), "a good book".into()))
        );
        let requests = served.join().unwrap();
        assert!(requests[0].contains("text into English. Keep"));
        assert!(requests[1].contains("<best English equivalent>"));
    }

    #[test]
    fn an_answer_in_another_language_is_noticed() {
        assert!(wrong_script("解锁音乐 (ncm)", "fa"));
        assert!(wrong_script("Unlock music", "ar"));
        assert!(!wrong_script("باز کردن قفل QQ音乐 (ncm)", "fa"));
        assert!(!wrong_script("123", "fa"));
        assert!(!wrong_script("解锁音乐", "en"));
    }

    #[test]
    fn text_is_read_from_an_image() {
        let reply = r#"{"text": "Exit", "persian": false, "translation": "خروج"}"#;
        let (cfg, served) = server(&[("200 OK", &said(reply)), ("200 OK", &said("sorry"))]);
        let read = ocr(&cfg, b"png").unwrap();
        assert_eq!(
            (&*read.source, &*read.text, &*read.target),
            ("Exit", "خروج", "fa")
        );
        assert_eq!(ocr(&cfg, b"").unwrap_err(), "no JSON in reply");
        let request = &served.join().unwrap()[0];
        assert!(request.contains("data:image/png;base64,cG5n"));
        assert!(request.contains("into English if the text is Persian, otherwise into Persian."));
    }

    #[test]
    fn a_rewrite_uses_its_instruction() {
        let (cfg, served) = server(&[("200 OK", &said("سلام")), ("200 OK", &said("سلام"))]);
        assert_eq!(rewrite(&cfg, 3, "x").unwrap(), "سلام");
        assert_eq!(rewrite(&cfg, 4, "salam").unwrap(), "سلام");
        let requests = served.join().unwrap();
        assert!(requests[0].contains("every important point. Keep the meaning"));
        assert!(!requests[1].contains("Keep the meaning"));
    }
}
