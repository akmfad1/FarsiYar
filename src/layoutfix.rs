//! Retype text typed with the wrong keyboard layout (like Mahou), by hand or automatically, and
//! replace the abbreviations of ready texts.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::config::Store;
use crate::hotkeys::{Combo, KeyEvent, Mouse};
use crate::win::*;

const SPACE: u16 = 0x20;
const MAX_KEYS: usize = 300;

/// A typed character: its key and the layout it was typed with.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    vk: u16,
    shift: bool,
    layout: isize,
}

type Words = HashMap<String, f32>;

struct WordLists {
    en: Words,
    fa: Words,
}

impl WordLists {
    /// word -> rank in [0, 1): the lists are sorted by frequency, most common first.
    fn load() -> Self {
        let ranks = |text: &str| {
            let count = text.split_whitespace().count() as f32;
            let mut words = Words::new();
            for (i, w) in text.split_whitespace().enumerate() {
                words.entry(persian_letters(w)).or_insert(i as f32 / count);
            }
            words
        };
        WordLists {
            en: ranks(include_str!("../data/words_en.txt")),
            fa: ranks(include_str!("../data/words_fa.txt")),
        }
    }

    /// The list for a layout, None if there is none for its language.
    fn of(&self, layout: isize) -> Option<&Words> {
        layout_lang(layout).map(|lang| if lang == "en" { &self.en } else { &self.fa })
    }
}

fn persian_letters(word: &str) -> String {
    word.replace('ي', "ی").replace('ك', "ک")
}

fn normalize(word: &str) -> String {
    let word = persian_letters(&word.to_lowercase());
    word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_')
        .into()
}

/// What the keys type, in their own layouts or all in `layout`.
fn render(keys: &[Key], layout: Option<isize>) -> String {
    let typed = |k: &Key| {
        Layout::of(layout.unwrap_or(k.layout))
            .typed(k.vk, k.shift)
            .unwrap_or("")
            .to_string()
    };
    keys.iter().map(typed).collect()
}

/// Where the last word starts and where the spaces after it start.
fn last_word(keys: &[Key]) -> (usize, usize) {
    let end = keys
        .iter()
        .rposition(|k| k.vk != SPACE)
        .map_or(0, |i| i + 1);
    let start = keys[..end]
        .iter()
        .rposition(|k| k.vk == SPACE)
        .map_or(0, |i| i + 1);
    (start, end)
}

fn other(layout: isize, (a, b): (isize, isize)) -> isize {
    if layout == a { b } else { a }
}

/// The abbreviation right before the last space, typed with either layout: (its length, its text).
fn snippet<'a>(
    keys: &[Key],
    pair: (isize, isize),
    snippets: &'a indexmap::IndexMap<String, String>,
) -> Option<(usize, &'a str)> {
    let keys = &keys[..keys.len() - 1];
    let (start, end) = last_word(keys);
    if end != keys.len() || start == end {
        return None;
    }
    let forms = [None, Some(pair.0), Some(pair.1)].map(|layout| render(&keys[start..], layout));
    let text = forms.iter().find_map(|f| snippets.get(f))?;
    Some((forms[0].chars().count(), text))
}

/// Only the other layout makes the word before the last space a real word.
fn typed_wrong(
    keys: &[Key],
    pair: (isize, isize),
    words: &WordLists,
    min: usize,
    ignore: &[String],
) -> bool {
    let (start, end) = last_word(keys);
    let word = &keys[start..end];
    let Some(layout) = word.first().map(|k| k.layout) else {
        return false;
    };
    let dst = other(layout, pair);
    if word.len() < min || layout == dst || word.iter().any(|k| k.layout != layout) {
        return false;
    }
    let (Some(current), Some(target)) = (words.of(layout), words.of(dst)) else {
        return false;
    };
    let (typed, converted) = (
        normalize(&render(word, None)),
        normalize(&render(word, Some(dst))),
    );
    !typed.is_empty()
        && !ignore.contains(&typed)
        && !ignore.contains(&converted)
        && !current.contains_key(&typed)
        && target.contains_key(&converted)
}

/// Each word retyped with the layout that makes it a real word, and the layout of the last one.
/// Any other word follows the other words typed with its layout (converted or kept).
fn fix_layout(text: &str, (a, b): (isize, isize), words: &WordLists) -> (String, Option<isize>) {
    let (true, Some(words_a), Some(words_b)) = (a != b, words.of(a), words.of(b)) else {
        return (text.into(), None);
    };
    struct Word {
        part: usize,
        from_a: bool,
        converted: String,
        convert: Option<bool>,
    }
    // words and the spaces after them
    let mut parts: Vec<String> = vec![];
    for c in text.chars() {
        match parts.last_mut() {
            Some(p) if p.ends_with(char::is_whitespace) == c.is_whitespace() => p.push(c),
            _ => parts.push(c.into()),
        }
    }
    let mut found = vec![];
    let mut votes = [[0, 0], [0, 0]]; // typed with b, a -> [kept, converted]
    for (part, word) in parts
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.starts_with(char::is_whitespace))
    {
        let from_a = source_layout(word, a, b) == a;
        let (src, dst) = if from_a { (a, b) } else { (b, a) };
        let converted = convert_text(word, src, dst);
        if !word
            .chars()
            .chain(converted.chars())
            .any(char::is_alphabetic)
        {
            continue; // numbers, '?'; but ',' is "و"
        }
        // (characters lost as punctuation, rank) if it is a word
        let score = |form: &str, list: &Words| {
            let n = normalize(form);
            list.get(&n)
                .map(|rank| (form.chars().count() - n.chars().count(), *rank))
        };
        let (list, other_list) = if from_a {
            (words_a, words_b)
        } else {
            (words_b, words_a)
        };
        let convert = match (score(word, list), score(&converted, other_list)) {
            (Some(_), None) => Some(false),
            (None, Some(_)) => Some(true),
            // ']i' is "i" and "چه"; 'lk' is a rare word, "من" a common one
            (Some(s), Some(d)) if s.0 != d.0 => Some(d.0 < s.0),
            (Some(s), Some(d)) if s.1.max(d.1) > 10.0 * s.1.min(d.1) => Some(d.1 <= s.1),
            _ => None,
        };
        if let Some(convert) = convert {
            votes[from_a as usize][convert as usize] += 1;
        }
        found.push(Word {
            part,
            from_a,
            converted,
            convert,
        });
    }
    let mut last = None;
    for w in found {
        let [kept, converted] = votes[w.from_a as usize];
        let convert = w.convert.unwrap_or(converted > kept);
        if convert {
            parts[w.part] = w.converted;
        }
        last = Some(if w.from_a != convert { a } else { b });
    }
    (parts.concat(), last)
}

#[derive(Default)]
struct State {
    /// Typed since the caret last moved
    keys: Vec<Key>,
    window: isize,
    excluded: bool,
    /// Both forms of the last automatic conversion, for undo
    auto_forms: Option<[String; 2]>,
    /// (before, after) of the last line fix, for undo
    fixed: Option<(String, String)>,
    /// The user's keys while text is retyped; they are sent afterwards, so that they do not mix with it
    held: Option<VecDeque<KeyEvent>>,
}

/// What a space starts, once it has reached the app.
enum Retype {
    /// Replace the abbreviation (its length with the space) with its text
    Snippet(usize, String),
    /// Convert the last word, decided when this many keys were typed
    Word(usize),
}

impl State {
    /// Hold the key back? A key-up may pass while nothing waits: its key went down before.
    fn hold(&mut self, key: KeyEvent) -> bool {
        match &mut self.held {
            Some(held) if key.down || !held.is_empty() => {
                held.push_back(key);
                true
            }
            _ => false,
        }
    }

    fn reset(&mut self) {
        self.keys.clear();
        self.auto_forms = None;
        self.fixed = None;
    }
}

pub fn is_modifier(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// The hook thread only records keys; conversions block and run on other threads.
pub struct LayoutFixer {
    store: Arc<Store>,
    /// Loaded in the background; automatic detection waits for it
    words: OnceLock<WordLists>,
    state: Mutex<State>,
}

impl LayoutFixer {
    pub fn start(store: Arc<Store>) -> Arc<Self> {
        let fixer = Arc::new(LayoutFixer {
            store,
            words: OnceLock::new(),
            state: Mutex::default(),
        });
        let this = fixer.clone();
        // keep slow first-time work out of the keyboard hook
        thread::spawn(move || {
            let (a, b) = this.pair();
            Layout::of(a);
            Layout::of(b);
            this.words.get_or_init(WordLists::load);
        });
        fixer
    }

    fn pair(&self) -> (isize, isize) {
        layout_pair(&self.store.get().layouts)
    }

    // ---------- hook thread ----------

    pub fn on_mouse(&self, event: Mouse) {
        if event != Mouse::LeftUp {
            self.state.lock().unwrap().reset(); // the caret moves: the last word is gone
        }
    }

    /// Returns whether to hold the key back. `own` are the registered hotkeys: they must not clear the
    /// word they convert (e.g. Insert).
    pub fn on_key(self: &Arc<Self>, key: KeyEvent, own: &Arc<Mutex<Vec<Combo>>>) -> bool {
        if self.state.lock().unwrap().hold(key) {
            return true;
        }
        if let Some(retype) = self.record(key, &own.lock().unwrap()) {
            self.state.lock().unwrap().held = Some(VecDeque::new());
            let (this, own) = (self.clone(), own.clone());
            thread::spawn(move || this.retype(retype, &own));
        }
        false
    }

    /// Add the key to the typed text; a space may complete something to retype.
    fn record(&self, KeyEvent { vk, down, .. }: KeyEvent, own: &[Combo]) -> Option<Retype> {
        let mods = held_mods();
        if !down || is_modifier(vk) || own.contains(&(mods.0, vk)) {
            return None;
        }
        let fg = foreground();
        let cfg = self.store.get();
        let mut state = self.state.lock().unwrap();
        if fg.hwnd.0 as isize != state.window {
            state.window = fg.hwnd.0 as isize;
            state.keys.clear();
            state.excluded = !cfg.excluded_apps.is_empty()
                && cfg.excluded_apps.contains(&process_name(fg.process));
        }
        if state.excluded {
            return None;
        }
        // Enter, Tab, Esc and the keys that move the caret; and shortcuts, which are not text
        if matches!(vk, 0x0D | 0x09 | 0x1B | 0x21..=0x28 | 0x2D | 0x2E)
            || mods.0 & !MOD_SHIFT.0 != 0
        {
            state.reset();
            return None;
        }
        if vk == VK_BACK.0 {
            state.keys.pop();
        } else if is_char_key(vk) {
            let key = Key {
                vk,
                shift: mods.contains(MOD_SHIFT),
                layout: thread_layout(fg.thread),
            };
            if Layout::of(key.layout).typed(vk, key.shift).is_none() {
                state.reset();
                return None;
            }
            state.keys.push(key);
            if state.keys.len() > MAX_KEYS {
                state.keys.remove(0);
            }
        } else {
            return None; // Pause, F keys…: leave the buffer as it is
        }
        state.auto_forms = None;
        state.fixed = None;
        if vk != SPACE {
            return None;
        }
        let pair = layout_pair(&cfg.layouts);
        if cfg.snippets_on
            && let Some((len, text)) = snippet(&state.keys, pair, &cfg.snippets)
        {
            state.reset();
            return Some(Retype::Snippet(len + 1, text.into()));
        }
        if cfg.autoswitch
            && let Some(words) = self.words.get()
            && typed_wrong(
                &state.keys,
                pair,
                words,
                cfg.autoswitch_min,
                &cfg.autoswitch_ignore,
            )
        {
            return Some(Retype::Word(state.keys.len()));
        }
        None
    }

    /// Retype, then send the keys held back meanwhile; they may complete the next thing to retype.
    fn retype(&self, first: Retype, own: &Mutex<Vec<Combo>>) {
        let mut next = Some(first);
        loop {
            if let Some(retype) = next.take() {
                thread::sleep(Duration::from_millis(30)); // the space reaches the app first
                match retype {
                    Retype::Snippet(len, text) => {
                        send_backspaces(len);
                        paste(&text, true);
                    }
                    Retype::Word(len) => _ = self.convert_typed(false, Some(len)),
                }
            }
            let key = {
                let mut state = self.state.lock().unwrap();
                let key = state.held.as_ref().and_then(|held| held.front().copied());
                if key.is_none() {
                    state.held = None;
                }
                key
            };
            let Some(key) = key else { return };
            next = self.record(key, &own.lock().unwrap());
            send_key(key);
            // only now: until it is sent, its key-up must wait too
            if let Some(held) = &mut self.state.lock().unwrap().held {
                held.pop_front();
            }
        }
    }

    // ---------- conversions ----------

    /// Retype the last word (or line) with the other layout; again to undo. Nothing typed since the
    /// caret moved (pasted or older text): take it from the screen.
    pub fn convert(&self, whole_line: bool) {
        wait_modifiers_released();
        if !self.convert_typed(whole_line, None) {
            self.convert_on_screen(whole_line);
        }
    }

    /// `auto`: how many keys were typed when an automatic conversion was decided.
    fn convert_typed(&self, whole_line: bool, auto: Option<usize>) -> bool {
        let pair = self.pair();
        let mut state = self.state.lock().unwrap();
        if auto.is_some_and(|len| len != state.keys.len()) {
            return true; // typing went on before the automatic conversion could run
        }
        let (word, end) = last_word(&state.keys);
        let start = if whole_line { 0 } else { word };
        if start == end {
            return false;
        }
        let before = render(&state.keys[start..], None);
        let typed = normalize(&render(&state.keys[start..end], None));
        for k in &mut state.keys[start..end] {
            k.layout = other(k.layout, pair);
        }
        let after = render(&state.keys[start..], None);
        let target = state.keys[end - 1].layout;
        let converted = normalize(&render(&state.keys[start..end], None));
        let undone = state.auto_forms.take();
        state.auto_forms = auto.map(|_| [typed, converted]);
        drop(state);

        send_backspaces(before.chars().count());
        send_text(&after);
        self.switch(target);
        if let Some(forms) = undone {
            // the user undid an automatic conversion: never convert this word again
            if let Err(e) = self.store.update(|c| c.autoswitch_ignore.extend(forms)) {
                eprintln!("config error: {e}");
            }
        }
        true
    }

    fn convert_on_screen(&self, whole_line: bool) {
        if self
            .store
            .get()
            .excluded_apps
            .contains(&process_name(foreground().process))
        {
            return;
        }
        let text = copy_line();
        // words end at spaces only: a letter typed with the wrong layout may be punctuation (";" is "ک")
        let word = text.trim_end().rfind(char::is_whitespace);
        let start = match word {
            Some(i) if !whole_line => i + text[i..].chars().next().unwrap().len_utf8(),
            _ => 0,
        };
        if !text[start..].trim().is_empty() {
            self.state.lock().unwrap().fixed = None; // the line is no longer as fix_line left it
            self.paste_converted(&text[start..], &text[..start], true);
        }
    }

    pub fn convert_selection(&self) {
        let text = copy_selection();
        if !text.is_empty() {
            self.paste_converted(&text, "", false);
        }
    }

    /// Paste `prefix` + `text` converted to the other layout over the selection.
    fn paste_converted(&self, text: &str, prefix: &str, keep: bool) {
        let pair = self.pair();
        let src = source_layout(text, pair.0, pair.1);
        let dst = other(src, pair);
        paste(&(prefix.to_string() + &convert_text(text, src, dst)), keep);
        self.switch(dst);
    }

    fn switch(&self, layout: isize) {
        if self.store.get().switch_layout {
            switch_layout(layout);
            // the app switches when it gets to it; the keys sent next are for the new layout
            let start = Instant::now();
            while thread_layout(foreground().thread) != layout
                && start.elapsed() < Duration::from_millis(300)
            {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Retype the last line with the right layout word by word, then let `spell` correct it (None: it
    /// could not); again right away to undo.
    pub fn fix_line(&self, spell: impl FnOnce(&str) -> Option<String>) {
        wait_modifiers_released();
        let (undo, keys) = {
            let mut state = self.state.lock().unwrap();
            (state.fixed.take(), state.keys.clone())
        };
        if let Some((before, after)) = undo {
            send_backspaces(after.chars().count());
            return paste(&before, true);
        }
        // the caret moved since the line was typed: take it from the screen
        let before = if keys.is_empty() {
            copy_line()
        } else {
            render(&keys, None)
        };
        if before.is_empty() {
            return;
        }
        let (mut after, layout) = match self.words.get() {
            Some(words) => fix_layout(&before, self.pair(), words),
            None => (before.clone(), None),
        };
        let core = after.trim();
        if !core.is_empty()
            && let Some(fixed) = spell(core)
        {
            let fixed = fixed.trim();
            // a reply, not an essay
            if !fixed.is_empty() && fixed.chars().count() < 2 * core.chars().count() + 20 {
                after = after.replacen(core, fixed, 1);
            }
        }
        {
            let mut state = self.state.lock().unwrap();
            if state.keys != keys {
                return; // typing went on or the caret moved: the line is not where it was
            }
            if after == before && !keys.is_empty() {
                return; // (a selected line is pasted back as it was, so the selection goes)
            }
            state.reset();
            state.fixed = (after != before).then(|| (before.clone(), after.clone()));
        }
        if !keys.is_empty() {
            send_backspaces(before.chars().count());
        }
        paste(&after, true);
        if let Some(layout) = layout {
            self.switch(layout);
        }
    }
}

fn paste(text: &str, keep: bool) {
    if let Err(e) = paste_text(text, keep) {
        eprintln!("clipboard error: {e}");
    }
}

/// Select and copy the line up to the caret, "" if there is none.
fn copy_line() -> String {
    select_to_line_start();
    let text = copy_selection();
    if text.trim_matches(['\r', '\n']).contains('\n') {
        String::new()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The English and Persian layouts of this computer.
    fn layouts() -> (isize, isize) {
        let find = |lang| {
            keyboard_layouts()
                .into_iter()
                .find(|h| layout_lang(*h) == Some(lang))
        };
        (
            find("en").expect("an English layout"),
            find("fa").expect("a Persian layout"),
        )
    }

    /// The keys that type `text` with the English layout, pressed while `layout` is active.
    fn keys(text: &str, layout: isize) -> Vec<Key> {
        let typed = |vk, shift| Layout::of(layouts().0).typed(vk, shift).map(String::from);
        let find = |c: char| {
            (0..=0xFF)
                .filter(|vk| is_char_key(*vk))
                .flat_map(|vk| [(vk, false), (vk, true)])
                .find(|(vk, shift)| typed(*vk, *shift) == Some(c.to_string()))
                .unwrap()
        };
        text.chars()
            .map(|c| {
                let (vk, shift) = find(c);
                Key { vk, shift, layout }
            })
            .collect()
    }

    #[test]
    fn text_converts_both_ways() {
        let (en, fa) = layouts();
        assert_eq!(convert_text("sghl", en, fa), "سلام");
        assert_eq!(convert_text("اثممخ", fa, en), "hello");
        assert_eq!(
            (source_layout("sghl", en, fa), source_layout("سلام", en, fa)),
            (en, fa)
        );
    }

    #[test]
    fn last_word_ends_before_the_spaces() {
        let (en, _) = layouts();
        for (text, expected) in [
            ("ab cd  ", (3, 5)),
            ("ab", (0, 2)),
            ("  ", (0, 0)),
            ("", (0, 0)),
        ] {
            assert_eq!(last_word(&keys(text, en)), expected, "{text:?}");
        }
    }

    #[test]
    fn abbreviations_match_in_either_layout() {
        let (en, fa) = layouts();
        let snippets = indexmap::IndexMap::from([(";sig".to_string(), "با احترام".to_string())]);
        for layout in [en, fa] {
            assert_eq!(
                snippet(&keys("a ;sig ", layout), (en, fa), &snippets),
                Some((4, "با احترام"))
            );
        }
        for text in ["a;sig ", ";sig  ", " "] {
            assert_eq!(
                snippet(&keys(text, en), (en, fa), &snippets),
                None,
                "{text:?}"
            );
        }
    }

    #[test]
    fn only_a_wrongly_typed_word_is_detected() {
        let ((en, fa), words) = (layouts(), WordLists::load());
        let wrong = |text, layout, ignore: &[String]| {
            typed_wrong(&keys(text, layout), (en, fa), &words, 3, ignore)
        };
        assert!(wrong("sghl ", en, &[]) && wrong("hello ", fa, &[]));
        assert!(!wrong("hello ", en, &[]) && !wrong("sghl ", fa, &[]));
        for word in ["git ", "npm ", "sql ", "json ", "sg "] {
            assert!(!wrong(word, en, &[]), "{word}");
        }
        assert!(!wrong("sghl ", en, &["سلام".into()]));
    }

    #[test]
    fn keys_wait_while_text_is_retyped() {
        let key = |vk, down| KeyEvent {
            vk,
            scan: 0,
            extended: false,
            down,
        };
        let mut state = State::default();
        assert!(!state.hold(key(0x41, true)));
        state.held = Some(VecDeque::new());
        assert!(!state.hold(key(SPACE, false))); // it went down before
        assert!(state.hold(key(0x41, true)));
        // Shift went down before, but it belongs to the waiting letter
        assert!(state.hold(key(0xA0, false)));
        assert!(state.hold(key(0x41, false)));
        assert_eq!(state.held.unwrap().len(), 3);
    }

    #[test]
    fn a_line_is_fixed_word_by_word() {
        let ((en, fa), words) = (layouts(), WordLists::load());
        let fix = |text: &str| fix_layout(text, (en, fa), &words);
        assert_eq!(fix("sghl hello"), ("سلام hello".into(), Some(en)));
        assert_eq!(fix("]i sghl lk"), ("چه سلام من".into(), Some(fa)));
        assert_eq!(fix("hello  world 12"), ("hello  world 12".into(), Some(en)));
        assert_eq!(fix("12 ?"), ("12 ?".into(), None));
    }
}
