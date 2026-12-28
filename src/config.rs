//! Settings (config.json) and the recent-text lists (history.json, translations.json).
use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard};
use std::{fs, io};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const HISTORY_SIZE: usize = 10;

const DEFAULT_HOTKEYS: [(&str, &str); 12] = [
    ("dictate", "ctrl+alt+space"),
    ("translate", "ctrl+alt+t"),
    ("ocr", "ctrl+alt+o"),
    ("convert_word", "pause"),
    ("convert_line", "shift+pause"),
    ("convert_selection", "scrolllock"),
    ("fix_line", "alt+pause"),
    ("translate_window", ""),
    ("translate_replace", "ctrl+alt+r"),
    ("text_menu", "ctrl+alt+e"),
    ("dates", ""),
    ("toggle_hotkeys", ""),
];

/// The file format of the Python version: a user's config.json keeps working.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub dictation_on: bool,
    pub translate_on: bool,
    pub ocr_on: bool,
    pub text_menu_on: bool,
    pub selection_bar: bool,
    pub layout_on: bool,
    pub autoswitch: bool,
    pub snippets_on: bool,
    pub api_base: String,
    pub api_key: String,
    pub model: String,
    pub language: String,
    /// Write while speaking; only with the model on this computer
    pub live_typing: bool,
    pub fix_latin: bool,
    pub fix_model: String,
    pub beep: bool,
    pub indicator: bool,
    /// "" = Windows default
    pub microphone: String,
    pub max_seconds: u32,
    /// "llm" (Hormouz) or "google"
    pub translate_engine: String,
    pub translate_model: String,
    pub ocr_model: String,
    pub target_for_persian: String,
    pub target_for_other: String,
    pub dictionary: bool,
    pub tts_model: String,
    /// Two layout handles as hex strings; empty = the first two installed
    pub layouts: Vec<String>,
    pub switch_layout: bool,
    /// The line fix also corrects spelling with `fix_model`
    pub spell_ai: bool,
    pub autoswitch_min: usize,
    pub autoswitch_ignore: Vec<String>,
    pub excluded_apps: Vec<String>,
    /// Abbreviation -> text; a typed abbreviation and a space are replaced
    pub snippets: IndexMap<String, String>,
    /// auto | light | dark
    pub theme: String,
    pub hotkeys: IndexMap<String, String>,
    /// Settings this version does not know stay in the file
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        let gemini = "google/gemini-3.1-flash-lite";
        Config {
            dictation_on: true,
            translate_on: true,
            ocr_on: true,
            text_menu_on: true,
            selection_bar: true,
            layout_on: true,
            autoswitch: false,
            snippets_on: true,
            api_base: "https://api.hormouz.net/v1".into(),
            api_key: String::new(),
            model: "elevenlabs/scribe-v2".into(),
            language: "fa".into(),
            live_typing: true,
            fix_latin: true,
            fix_model: gemini.into(),
            beep: true,
            indicator: true,
            microphone: String::new(),
            max_seconds: 120,
            translate_engine: "llm".into(),
            translate_model: gemini.into(),
            ocr_model: gemini.into(),
            target_for_persian: "en".into(),
            target_for_other: "fa".into(),
            dictionary: true,
            tts_model: "openai/gpt-4o-mini-tts".into(),
            layouts: vec![],
            switch_layout: true,
            spell_ai: true,
            autoswitch_min: 3,
            autoswitch_ignore: vec![],
            excluded_apps: vec![],
            snippets: IndexMap::new(),
            theme: "auto".into(),
            hotkeys: DEFAULT_HOTKEYS.map(|(k, v)| (k.into(), v.into())).into(),
            other: Map::new(),
        }
    }
}

impl Config {
    fn parse(text: &str) -> serde_json::Result<Self> {
        let mut saved: Map<String, Value> = serde_json::from_str(text)?;
        // settings of the dictation-only version
        if let Some(key) = saved.remove("hotkey") {
            saved.entry("hotkeys").or_insert_with(|| json!({}))["dictate"] = key;
        }
        if saved.get("fix_model") == Some(&json!("")) {
            saved.insert("fix_latin".into(), json!(false));
            saved.remove("fix_model");
        }
        let mut cfg: Config = serde_json::from_value(saved.into())?;
        let mut hotkeys = Config::default().hotkeys;
        hotkeys.extend(cfg.hotkeys);
        cfg.hotkeys = hotkeys;
        Ok(cfg)
    }

    /// The hotkeys to register: those of a feature that is off are left out.
    pub fn active_hotkeys(&self) -> Vec<(String, String)> {
        let on = |name: &str| match name {
            "dictate" => self.dictation_on,
            "translate" | "translate_window" | "translate_replace" => self.translate_on,
            "ocr" => self.ocr_on,
            "text_menu" => self.text_menu_on,
            "convert_word" | "convert_line" | "convert_selection" | "fix_line" => self.layout_on,
            _ => true,
        };
        self.hotkeys
            .iter()
            .filter(|(name, _)| on(name))
            .map(|(n, c)| (n.clone(), c.clone()))
            .collect()
    }
}

/// The settings shared by all threads; every change is saved at once.
pub struct Store {
    path: PathBuf,
    cfg: RwLock<Config>,
}

impl Store {
    /// A missing file gives the defaults; a broken one is an error, so it is never overwritten.
    pub fn open(path: &Path) -> io::Result<Self> {
        let cfg = match fs::read_to_string(path) {
            Ok(text) => Config::parse(&text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Config::default(),
            Err(e) => return Err(e),
        };
        Ok(Store {
            path: path.into(),
            cfg: RwLock::new(cfg),
        })
    }

    pub fn get(&self) -> RwLockReadGuard<'_, Config> {
        self.cfg.read().unwrap()
    }

    pub fn update(&self, change: impl FnOnce(&mut Config)) -> io::Result<()> {
        let mut cfg = self.cfg.write().unwrap();
        change(&mut cfg);
        fs::write(&self.path, serde_json::to_string_pretty(&*cfg)?)
    }
}

/// The last texts, newest first. An entry is {"text", "time"} and, for a translation, its result.
pub struct History {
    path: PathBuf,
    pub items: Vec<Map<String, Value>>,
}

impl History {
    pub fn open(path: &Path) -> Self {
        let text = fs::read_to_string(path).unwrap_or_default();
        let mut items: Vec<_> = serde_json::from_str(&text).unwrap_or_default();
        items.truncate(HISTORY_SIZE);
        History {
            path: path.into(),
            items,
        }
    }

    pub fn add(&mut self, mut entry: Map<String, Value>) -> io::Result<()> {
        entry.insert("time".into(), crate::win::local_time().into());
        self.items.insert(0, entry);
        self.items.truncate(HISTORY_SIZE);
        fs::write(&self.path, serde_json::to_string_pretty(&self.items)?)
    }

    pub fn clear(&mut self) -> io::Result<()> {
        self.items.clear();
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_example_file() {
        let example = Config::parse(include_str!("../config.example.json")).unwrap();
        assert_eq!(example, Config::default());
    }

    #[test]
    fn old_and_unknown_settings_survive() {
        let cfg = Config::parse(
            r#"{"hotkey": "f9", "fix_model": "", "later": 1, "hotkeys": {"ocr": "f8"}}"#,
        )
        .unwrap();
        assert_eq!(
            (cfg.hotkeys["dictate"].as_str(), cfg.hotkeys["ocr"].as_str()),
            ("f9", "f8")
        );
        assert_eq!(
            (cfg.hotkeys["convert_word"].as_str(), cfg.fix_latin),
            ("pause", false)
        );
        assert!(!cfg.fix_model.is_empty());
        assert_eq!(cfg.other["later"], 1);
        assert_eq!(
            Config::parse(&serde_json::to_string(&cfg).unwrap()).unwrap(),
            cfg
        );
    }

    #[test]
    fn hotkeys_of_a_disabled_feature_are_not_registered() {
        let cfg = Config {
            layout_on: false,
            ..Default::default()
        };
        let names: Vec<_> = cfg.active_hotkeys().into_iter().map(|h| h.0).collect();
        assert!(!names.contains(&"convert_word".into()) && names.contains(&"dictate".into()));
    }

    #[test]
    fn files_round_trip() {
        let dir = std::env::temp_dir().join(format!("farsiyar-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let store = Store::open(&path).unwrap();
        store
            .update(|c| {
                c.snippets.insert(";sig".into(), "با احترام".into());
            })
            .unwrap();
        assert_eq!(*Store::open(&path).unwrap().get(), *store.get());
        fs::write(&path, "{broken").unwrap();
        assert!(Store::open(&path).is_err());

        let path = dir.join("history.json");
        let mut history = History::open(&path);
        for i in 0..12 {
            history
                .add(Map::from_iter([("text".into(), json!(i.to_string()))]))
                .unwrap();
        }
        let mut history = History::open(&path);
        assert_eq!(
            (history.items.len(), &history.items[0]["text"]),
            (10, &json!("11"))
        );
        history.clear().unwrap();
        history.clear().unwrap();
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
