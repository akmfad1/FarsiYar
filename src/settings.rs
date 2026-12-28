//! Main window: a sidebar with pages, search and a status bar. Every change is saved at once.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;

use farsiyar::config::{Config, History};
use farsiyar::dates::{self, Calendar, persian_digits};
use farsiyar::hotkeys::{Combo, HotkeyError, combo_name, display, parse};
use farsiyar::translate::{TARGET_LANGS, is_rtl};
use farsiyar::{api, speech, win};
use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    group_box::GroupBoxVariant,
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    progress::Progress,
    setting::*,
    sidebar::{Sidebar, SidebarMenu, SidebarMenuItem},
    status_bar::StatusBar,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::dictation::State;
use crate::popup::toast;
use crate::{FarsiYar, cfg, file_text, has_mica, notify, on_ui, set_cfg, set_editing_hotkey};

const STT_MODELS: &[&str] = &[
    "elevenlabs/scribe-v2",
    "openai/gpt-4o-transcribe",
    "openai/gpt-4o-mini-transcribe",
    "openai/whisper-large-v3",
    speech::MODEL,
];
const CHAT_MODELS: &[&str] = &["google/gemini-3.1-flash-lite", "anthropic/claude-haiku-5.5"];
const TTS_MODELS: &[&str] = &["openai/gpt-4o-mini-tts", "openai/tts-1"];
const ACTIONS: [(&str, &str); 12] = [
    ("dictate", "شروع و توقف تایپ صوتی"),
    ("translate", "ترجمه متن انتخاب‌شده"),
    ("ocr", "خواندن متن از صفحه (OCR)"),
    ("translate_window", "باز کردن پنجره ترجمه"),
    ("translate_replace", "ترجمه و جایگزینی متن انتخاب‌شده"),
    ("text_menu", "منوی ویرایش متن انتخاب‌شده"),
    ("convert_word", "تبدیل آخرین کلمه به چیدمان دیگر"),
    ("convert_line", "تبدیل آخرین خط به چیدمان دیگر"),
    ("convert_selection", "تبدیل متن انتخاب‌شده به چیدمان دیگر"),
    ("fix_line", "اصلاح آخرین خط (چیدمان و املا)"),
    ("dates", "باز کردن صفحه تبدیل تاریخ"),
    ("toggle_hotkeys", "توقف و ادامه همه میانبرها"),
];

type Options = Vec<(SharedString, SharedString)>;
/// Year, month and day in a calendar
type Date = (Calendar, i64, i64, i64);
type Action = fn(&mut App);
type Setter = Box<dyn Fn(i64, &mut App)>;

/// A hotkey box that waits for keys.
struct Editing {
    name: &'static str,
    shown: String,
    pressed: Option<Combo>,
}

pub struct MainWindow {
    settings: Entity<SettingsState>,
    search: Entity<InputState>,
    snippets: Vec<(Entity<InputState>, Entity<TextareaState>)>,
    /// The text of a sound file, which the user may correct
    file_text: Entity<TextareaState>,
    /// The day on the date page
    date: Date,
    editing: Option<Editing>,
    /// Why the last hotkey was refused
    refused: Option<(&'static str, String)>,
    connection: SharedString,
    update: SharedString,
    _subscriptions: Vec<Subscription>,
}

// ---------- building blocks ----------

macro_rules! switch {
    ($title:expr, $field:ident) => {
        SettingItem::new(
            $title,
            SettingField::switch(|cx| cfg(cx).$field, |on, cx| set_cfg(cx, |c| c.$field = on)),
        )
    };
}

macro_rules! choice {
    ($title:expr, $field:ident, $options:expr) => {
        SettingItem::new(
            $title,
            SettingField::dropdown(
                $options,
                |cx| cfg(cx).$field.clone().into(),
                |value, cx| set_cfg(cx, |c| c.$field = value.into()),
            ),
        )
    };
}

macro_rules! number {
    ($title:expr, $field:ident, $min:expr, $max:expr, $step:expr) => {
        SettingItem::new(
            $title,
            SettingField::number_input(
                NumberFieldOptions {
                    min: $min,
                    max: $max,
                    step: $step,
                },
                |cx| cfg(cx).$field as f64,
                |value, cx| set_cfg(cx, |c| c.$field = value as _),
            ),
        )
    };
}

macro_rules! text {
    ($title:expr, $field:ident, $suggestions:expr) => {
        SettingItem::new(
            $title,
            text_box(
                stringify!($field),
                $suggestions,
                |c| c.$field.clone(),
                |c, value| c.$field = value.into(),
            ),
        )
    };
}

/// A left-aligned box for names and addresses, with a list of suggestions if there are any.
fn text_box(
    id: &'static str,
    suggestions: &'static [&'static str],
    get: fn(&Config) -> String,
    set: fn(&mut Config, &str),
) -> SettingField<SharedString> {
    SettingField::render(move |_, window, cx| {
        let secret = id == "api_key";
        let state = window.use_keyed_state(id, cx, |window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).masked(secret));
            let saving = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value();
                    set_cfg(cx, |c| set(c, value.trim()));
                }
            });
            (input, saving)
        });
        let input = state.read(cx).0.clone();
        let value = get(&cfg(cx));
        if !input.focus_handle(cx).is_focused(window) && input.read(cx).value() != value {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        Input::new(&input)
            .w(px(300.))
            .text_left()
            .when(secret, |this| this.mask_toggle())
            .when(!suggestions.is_empty(), |this| {
                let list = Button::new("list")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronDown);
                this.suffix(list.dropdown_menu(move |menu, _, _| {
                    suggestions.iter().fold(menu, |menu, name| {
                        let input = input.clone();
                        menu.item(PopupMenuItem::new(*name).on_click(move |_, window, cx| {
                            input.update(cx, |input, cx| input.set_value(*name, window, cx));
                            set_cfg(cx, |c| set(c, name));
                        }))
                    })
                }))
            })
    })
}

fn options<const N: usize>(list: [(&str, &str); N]) -> Options {
    let own = |s: &str| SharedString::from(s.to_string());
    list.map(|(value, title)| (own(value), own(title))).into()
}

fn numbers(range: std::ops::RangeInclusive<i64>, title: impl Fn(i64) -> String) -> Options {
    range
        .map(|n| (n.to_string().into(), title(n).into()))
        .collect()
}

/// Text of several lines. GPUI wraps right-to-left text from its end, so every word is an element of
/// its own; neighbouring Latin words stay together to keep their order.
pub fn paragraph(text: &str, cx: &App) -> Div {
    let latin_letter = |c: char| c.is_alphabetic() && c < '\u{590}';
    let latin = |word: &str| {
        word.chars()
            .find(|c| c.is_alphabetic())
            .is_some_and(latin_letter)
    };
    let left_to_right = text.contains(latin_letter) && !is_rtl(text);
    let mut words: Vec<String> = vec![];
    for word in text.split([' ', '\n']) {
        match words.last_mut() {
            Some(last) if !left_to_right && latin(last) && latin(word) => {
                last.push(' ');
                last.push_str(word);
            }
            _ => words.push(word.into()),
        }
    }
    h_flex()
        .when(!left_to_right, |this| this.flex_row_dir(cx))
        .flex_wrap()
        .gap_x(rems(0.22))
        .text_color(cx.theme().muted_foreground)
        .children(words.into_iter().map(|word| div().child(word)))
}

pub fn icon_button(id: impl Into<ElementId>, icon: IconName, tip: &'static str) -> Button {
    Button::new(id).ghost().small().icon(icon).tooltip(tip)
}

fn copy_button(id: impl Into<ElementId>, text: impl Into<String>) -> Button {
    let text = text.into();
    icon_button(id, IconName::Copy, "کپی").on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        toast(cx, "کپی شد");
    })
}

/// A group of setting rows.
struct Card {
    title: &'static str,
    items: Vec<SettingItem>,
    /// Title and action of the button below the card
    footer: Option<(&'static str, Action)>,
}

fn card(title: &'static str) -> Card {
    Card {
        title,
        items: vec![],
        footer: None,
    }
}

impl Card {
    fn row(mut self, item: SettingItem) -> Self {
        self.items.push(item);
        self
    }

    /// A row with an explanation below it; a search finds both by the words of either.
    fn explained(self, item: SettingItem, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        let title = match &item {
            SettingItem::Item { title, .. } => title.clone(),
            _ => SharedString::default(),
        };
        let words = [title, text.clone()];
        let below = SettingItem::render(move |_, _, cx| paragraph(&text, cx).mt(px(-12.)));
        self.row(item.keywords(words.clone()))
            .row(below.keywords(words))
    }

    fn text(self, text: &'static str) -> Self {
        self.row(SettingItem::render(move |_, _, cx| paragraph(text, cx)).keywords([text]))
    }

    fn element<E: IntoElement>(
        self,
        words: &'static str,
        render: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.row(SettingItem::render(move |_, window, cx| render(window, cx)).keywords([words]))
    }

    fn button(mut self, title: &'static str, action: Action) -> Self {
        self.footer = Some((title, action));
        self
    }

    fn matches(&self, query: &str) -> bool {
        self.items.iter().any(|item| match item {
            SettingItem::Item {
                title, keywords, ..
            } => {
                title.to_lowercase().contains(query)
                    || keywords.iter().any(|k| k.to_lowercase().contains(query))
            }
            SettingItem::Element { keywords, .. } => {
                keywords.iter().any(|k| k.to_lowercase().contains(query))
            }
        })
    }

    fn group(self) -> SettingGroup {
        let mut group = SettingGroup::new().items(self.items);
        if !self.title.is_empty() {
            group = group.title(self.title);
        }
        let Some((title, action)) = self.footer else {
            return group;
        };
        group.footer(move |_, cx| {
            let button = Button::new(title).small().label(title);
            h_flex()
                .flex_row_dir(cx)
                .child(button.on_click(move |_, _, cx| action(cx)))
        })
    }
}

/// The settings of the model on this computer, or the button that downloads it.
fn local_speech(card: Card) -> Card {
    static DOWNLOADING: AtomicBool = AtomicBool::new(false);
    if speech::ready() {
        return card.explained(
            switch!("تایپ هم‌زمان با گفتار", live_typing),
            "کلمه‌ها هنگام حرف زدن نوشته می‌شوند و در پایان هر جمله اصلاح می‌شوند. اگر میان کار تایپ یا \
             کلیک کنید، متن قبلی دیگر عوض نمی‌شود.",
        );
    }
    if DOWNLOADING.load(Relaxed) {
        return card.text("مدل در حال دانلود است…");
    }
    card.button("دانلود مدل (۳۶ مگابایت)", |cx| {
        DOWNLOADING.store(true, Relaxed);
        cx.refresh_windows();
        thread::spawn(|| {
            let message = match speech::download() {
                Ok(()) => "مدل گفتار دانلود شد و آماده است.".into(),
                Err(e) => format!("مدل گفتار دانلود نشد: {e}"),
            };
            DOWNLOADING.store(false, Relaxed);
            on_ui(move |cx| {
                notify(cx, &message);
                cx.refresh_windows();
            });
        });
    })
}

/// The last texts; a translation shows its source above it.
fn history(mut card: Card, history: &History, empty: &'static str) -> Card {
    if history.items.is_empty() {
        card = card.text(empty);
    }
    for (i, entry) in history.items.iter().enumerate() {
        let get = |key: &str| entry.get(key).and_then(|v| v.as_str()).map(str::to_string);
        let source = get("text").unwrap_or_default();
        let time = get("time").unwrap_or_default();
        let (text, above) = match get("translation") {
            Some(translation) => (translation, Some(source)),
            None => (source, None),
        };
        card = card.element("متن‌های اخیر", move |_, cx| {
            let above = above
                .as_deref()
                .map(|text| match text.char_indices().nth(117) {
                    Some((end, _)) => format!("{}…", &text[..end]),
                    None => text.to_string(),
                });
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .children(above.map(|text| paragraph(&text, cx)))
                        .child(paragraph(&text, cx).text_color(cx.theme().foreground)),
                )
                .child(paragraph(
                    time.split(' ').next_back().unwrap_or_default(),
                    cx,
                ))
                .child(copy_button(("copy", i), text.clone()))
        });
    }
    card
}

fn state_icon(state: State) -> &'static [u8] {
    match state {
        State::Idle => include_bytes!("../assets/app.ico"),
        State::Recording => include_bytes!("../assets/recording.ico"),
        State::Busy => include_bytes!("../assets/busy.ico"),
        State::Error => include_bytes!("../assets/error.ico"),
    }
}

/// The state of the program in one line, for the home page and the status bar.
fn status(cx: &App) -> String {
    let dictate = display(&cfg(cx).hotkeys["dictate"]);
    let dictate = if dictate.is_empty() {
        "بدون میانبر"
    } else {
        &dictate
    };
    let paused = if cx.global::<FarsiYar>().paused {
        "  ·  میانبرها متوقف‌اند"
    } else {
        ""
    };
    let state = cx.global::<FarsiYar>().services.dictation.state().text();
    format!("{state}  ·  تایپ صوتی: {dictate}{paused}")
}

// ---------- hotkey boxes ----------

/// A key while a hotkey box waits. The hook sends them: it sees keys that windows do not get, and
/// the keyboard layout makes no difference.
pub fn hotkey_key(cx: &mut App, key: Combo, down: bool) {
    let window = cx.global::<FarsiYar>().window.clone();
    if let Some(view) = window.and_then(|(_, view)| view.upgrade()) {
        view.update(cx, |view, cx| view.hotkey_key(key, down, cx));
    }
}

fn hotkey_error(name: &str, cx: &App) -> Option<&'static str> {
    Some(match cx.global::<FarsiYar>().hotkey_errors.get(name)? {
        HotkeyError::Taken => "برنامه دیگری این میانبر را گرفته است.",
        HotkeyError::Invalid => "این میانبر نامعتبر است.",
    })
}

impl MainWindow {
    fn hotkey_key(&mut self, (mods, vk): Combo, down: bool, cx: &mut Context<Self>) {
        let Some(editing) = &mut self.editing else {
            return;
        };
        cx.notify();
        if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
            let held = combo_name((win::held_mods().0, 0));
            let held = held.rsplit_once('+').map_or("", |(mods, _)| mods);
            editing.shown = if held.is_empty() {
                String::new()
            } else {
                format!("{} + …", display(held))
            };
            return;
        }
        if down {
            editing.pressed = Some((mods, vk));
            return;
        }
        // the end is at key up, so that the window has already ignored the key
        let Some(combo) = editing.pressed.take_if(|pressed| pressed.1 == vk) else {
            return;
        };
        let name = editing.name;
        let combo = match combo {
            (0, 0x1B) => return self.stop_editing(cx), // Esc
            (0, 0x08 | 0x2E) => String::new(),         // Backspace, Delete
            combo => combo_name(combo),
        };
        if combo.is_empty() || parse(&combo).is_some() {
            self.stop_editing(cx);
            self.set_hotkey(name, combo, cx);
        }
    }

    fn stop_editing(&mut self, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            set_editing_hotkey(cx, false);
            cx.notify();
        }
    }

    fn set_hotkey(&mut self, name: &'static str, combo: String, cx: &mut Context<Self>) {
        let used = |(other, _): &&(&str, &str)| {
            !combo.is_empty() && *other != name && cfg(cx).hotkeys[*other] == combo
        };
        self.refused = ACTIONS
            .iter()
            .find(used)
            .map(|(_, title)| (name, format!("این میانبر برای «{title}» است.")));
        if self.refused.is_none() {
            set_cfg(cx, |c| _ = c.hotkeys.insert(name.into(), combo));
        }
        cx.notify();
    }

    fn hotkey_row(
        &self,
        name: &'static str,
        title: &'static str,
        cx: &Context<Self>,
    ) -> SettingItem {
        let this = cx.entity();
        let combo = display(&cfg(cx).hotkeys[name]);
        let editing = self.editing.as_ref().filter(|e| e.name == name);
        let label = match editing {
            Some(e) if e.shown.is_empty() => "کلیدها را بزنید…".into(),
            Some(e) => e.shown.clone(),
            None if combo.is_empty() => "بدون میانبر".into(),
            None => combo,
        };
        let active = editing.is_some();
        let field = SettingField::render(move |_, _, cx| {
            let set = |combo: fn(&str) -> String| {
                let this = this.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    this.update(cx, |view, cx| view.set_hotkey(name, combo(name), cx))
                }
            };
            let edit = this.clone();
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .child(
                    Button::new("keys")
                        .outline()
                        .w(px(190.))
                        .label(label.clone())
                        .when(active, |this| this.primary())
                        .on_click(move |_, _, cx| {
                            edit.update(cx, |view, _| {
                                view.refused = None;
                                view.editing = Some(Editing {
                                    name,
                                    shown: String::new(),
                                    pressed: None,
                                });
                            });
                            set_editing_hotkey(cx, true);
                        }),
                )
                .child(
                    icon_button("default", IconName::Undo2, "پیش‌فرض")
                        .on_click(set(|name| Config::default().hotkeys[name].clone())),
                )
                .child(
                    icon_button("none", IconName::X, "بدون میانبر")
                        .on_click(set(|_| String::new())),
                )
        });
        SettingItem::new(title, field)
    }

    // ---------- pages ----------

    fn home(&self, cx: &App) -> Vec<Card> {
        let app = card("").element("فارسی‌یار", |_, cx| {
            let state = cx.global::<FarsiYar>().services.dictation.state();
            let icon = Image::from_bytes(ImageFormat::Ico, state_icon(state).to_vec());
            h_flex()
                .flex_row_dir(cx)
                .gap_3()
                .child(img(std::sync::Arc::new(icon)).size(px(52.)))
                .child(
                    v_flex()
                        .items_end()
                        .child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::BOLD)
                                .child("فارسی‌یار"),
                        )
                        .child(status(cx)),
                )
        });
        let hint = |text: &str, names: &[&str]| {
            let combos: Vec<_> = names
                .iter()
                .map(|name| display(&cfg(cx).hotkeys[*name]).replace(' ', "\u{a0}"))
                .filter(|combo| !combo.is_empty())
                .collect();
            let label = if combos.is_empty() {
                ""
            } else {
                " میانبر: "
            };
            format!("{text}{label}{}", combos.join(" · "))
        };
        let features = card("قابلیت‌ها")
            .explained(
                switch!("تایپ صوتی", dictation_on),
                hint("صدا به متن فارسی تبدیل و هر جا مکان‌نما باشد نوشته می‌شود.", &["dictate"]),
            )
            .explained(
                switch!("ترجمه", translate_on),
                hint(
                    "ترجمه متن انتخاب‌شده در پنجره کنار موس، و ترجمه و جایگزینی.",
                    &["translate", "translate_window", "translate_replace"],
                ),
            )
            .explained(
                switch!("خواندن متن از صفحه (OCR)", ocr_on),
                hint("دور متن روی صفحه کادر بکشید تا متن و ترجمه‌اش را بگیرید.", &["ocr"]),
            )
            .explained(
                switch!("منوی ویرایش متن", text_menu_on),
                hint(
                    "درست‌نویسی، بازنویسی، فینگلیش به فارسی و خواندن متن انتخاب‌شده.",
                    &["text_menu"],
                ),
            )
            .explained(
                switch!("نوار ابزار انتخاب با موس", selection_bar),
                "پس از انتخاب متن با موس، دکمه‌های ترجمه، ویرایش و خواندن کنار موس می‌آیند.",
            )
            .explained(
                switch!("تبدیل چیدمان کیبورد", layout_on),
                hint(
                    "آخرین کلمه، آخرین خط یا متن انتخاب‌شده با چیدمان دیگر نوشته می‌شود، و آخرین خط از \
                     نظر چیدمان و املا اصلاح می‌شود.",
                    &["convert_word", "convert_line", "convert_selection", "fix_line"],
                ),
            )
            .explained(
                switch!("تشخیص خودکار چیدمان", autoswitch),
                "کلمه‌ای که با چیدمان اشتباه تایپ شود، با زدن فاصله درست می‌شود.",
            )
            .explained(
                switch!("متن‌های آماده", snippets_on),
                "کوته‌نوشت و سپس فاصله، جای خود را به متن کامل می‌دهد.",
            );
        vec![app, features]
    }

    fn dictation(&self, cx: &App) -> Vec<Card> {
        let mut microphones = options([("", "پیش‌فرض ویندوز")]);
        microphones.extend(
            win::microphones()
                .into_iter()
                .map(|m| (m.clone().into(), m.into())),
        );
        let languages = options([("fa", "فارسی"), ("en", "انگلیسی"), ("", "تشخیص خودکار")]);
        let speech_to_text = card("تبدیل گفتار به متن").explained(
            text!("مدل گفتار به متن", model, STT_MODELS),
            "local/tinyasr-fa مدل فارسی TinyASR است و روی همین رایانه، بدون اینترنت و کلید API کار می‌کند.",
        );
        vec![
            card("ضبط")
                .row(choice!("میکروفون", microphone, microphones))
                .row(number!(
                    "حداکثر مدت ضبط (ثانیه)",
                    max_seconds,
                    10.,
                    600.,
                    10.
                ))
                .row(switch!("بوق شروع و پایان ضبط", beep))
                .explained(
                    switch!("نشانگر شناور ضبط", indicator),
                    "کادر کوچکی پایین صفحه زمان ضبط و شدت صدا را نشان می‌دهد. Esc ضبط را لغو می‌کند.",
                ),
            if cfg(cx).model == speech::MODEL {
                local_speech(speech_to_text)
            } else {
                speech_to_text
                    .row(choice!("زبان گفتار", language, languages))
                    .row(switch!("اصلاح کلمه‌های لاتین", fix_latin))
                    .row(text!("مدل اصلاح", fix_model, CHAT_MODELS))
            },
            history(
                card("۱۰ متن آخر"),
                &cx.global::<FarsiYar>().dictated,
                "هنوز متنی تایپ نشده است.",
            )
            .button("پاک کردن متن‌ها", |cx| {
                clear(cx, |app| &mut app.dictated)
            }),
        ]
    }

    fn file_page(&self, cx: &App) -> Vec<Card> {
        let running = |cx: &App| {
            let file = cx.global::<FarsiYar>().file.as_ref();
            file.is_some_and(|file| file.progress.is_some())
        };
        let choose = move |_: &mut Window, cx: &mut App| {
            let button = Button::new("choose")
                .primary()
                .small()
                .label("انتخاب فایل…")
                .disabled(running(cx));
            h_flex()
                .flex_row_dir(cx)
                .child(button.on_click(|_, _, cx| file_text::choose(cx)))
        };
        let mut cards = vec![
            card("تبدیل فایل صوتی به متن")
                .text(
                    "فایل را انتخاب کنید یا روی این پنجره بکشید. پیام صوتی تلگرام و واتساپ و صدای ویدیو هم \
                     خوانده می‌شود. فرمت‌ها: MP3 M4A WAV OGG OPUS FLAC WMA AMR AIFF MP4 WEBM",
                )
                .text("مدل و زبان گفتار همان است که در صفحه «تایپ صوتی» انتخاب شده است.")
                .element("انتخاب فایل", choose),
        ];
        let app = cx.global::<FarsiYar>();
        let Some(file) = &app.file else {
            return cards;
        };
        let status = match (file.progress, &file.error) {
            (Some(0), _) => "در حال تبدیل…".into(),
            (Some(percent), _) => {
                format!("در حال تبدیل… {}٪", persian_digits(percent))
            }
            (_, Some(e)) => format!("کامل نشد: {}", e.chars().take(200).collect::<String>()),
            _ if file.text.is_empty() => "گفتاری در این فایل پیدا نشد.".into(),
            _ => String::new(),
        };
        let (name, area) = (file.name(), self.file_text.clone());
        let (progress, text) = (file.progress, file.text.clone());
        cards.push(card("متن فایل").element("متن فایل", move |_, cx| {
            let button = |title: &'static str| Button::new(title).small().label(title);
            let copied = text.clone();
            let buttons = if progress.is_some() {
                vec![button("توقف").on_click(|_, _, cx| {
                    if let Some(file) = &mut cx.global_mut::<FarsiYar>().file {
                        file.stop();
                    }
                    cx.refresh_windows();
                })]
            } else {
                vec![
                    button("کپی").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        toast(cx, "کپی شد");
                    }),
                    button("ذخیره…").on_click(|_, _, cx| file_text::save(cx)),
                ]
            };
            let head = h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(div().min_w_0().truncate().child(name.clone()))
                .child(div().flex_1())
                .when(progress.is_some() || !text.is_empty(), |this| {
                    this.children(buttons)
                });
            let bar = |p: u32| Progress::new("progress").loading(p == 0).value(p as f32);
            v_flex()
                .gap_2()
                .child(head)
                .when(!status.is_empty(), |this| {
                    this.child(paragraph(&status, cx))
                })
                .children(progress.map(bar))
                .when(!text.is_empty(), |this| {
                    let area = Textarea::new(&area).h(px(240.));
                    this.child(area.readonly(progress.is_some()))
                })
        }));
        cards
    }

    pub fn show_file_text(&self, window: &mut Window, cx: &mut Context<Self>) {
        let file = cx.global::<FarsiYar>().file.as_ref();
        let text = file.map_or(String::new(), |file| file.text.clone());
        self.file_text
            .update(cx, |state, cx| state.set_value(text, window, cx));
    }

    fn translation(&self, cx: &App) -> Vec<Card> {
        let languages = || options(TARGET_LANGS.map(|(code, title, _)| (code, title)));
        let engines = options([("llm", "هوش مصنوعی (هرمز)"), ("google", "Google رایگان")]);
        vec![
            card("ترجمه")
                .explained(
                    choice!("موتور ترجمه", translate_engine, engines),
                    "اگر هوش مصنوعی در دسترس نباشد، Google جایگزین می‌شود.",
                )
                .row(text!("مدل ترجمه", translate_model, CHAT_MODELS))
                .row(choice!("ترجمه متن فارسی به", target_for_persian, languages()))
                .row(choice!("ترجمه متن‌های دیگر به", target_for_other, languages()))
                .explained(
                    switch!("فرهنگ لغت تک‌کلمه", dictionary),
                    "برای یک یا دو کلمه، چند معنی و یک مثال هم نشان داده می‌شود.",
                ),
            card("ویرایش و خواندن متن")
                .explained(
                    text!("مدل خواندن با صدا", tts_model, TTS_MODELS),
                    "دکمه بلندگو در پنجره ترجمه و «خواندن با صدا» در منوی ویرایش، متن فارسی و انگلیسی \
                     را می‌خوانند.",
                )
                .text(
                    "متن را هر جای ویندوز انتخاب کنید و میانبر منوی ویرایش را بزنید: درست‌نویسی \
                     (نیم‌فاصله، ی و ک فارسی، نشانه‌گذاری)، رسمی‌تر، دوستانه‌تر، کوتاه‌تر، فینگلیش به \
                     فارسی، ترجمه و جایگزینی، و خواندن با صدا. نتیجه جای متن انتخاب‌شده می‌نشیند. \
                     درست‌نویسی و بازنویسی با «مدل ترجمه» انجام می‌شوند.",
                ),
            card("خواندن متن از صفحه (OCR)").explained(
                text!("مدل OCR", ocr_model, CHAT_MODELS),
                "با میانبر OCR دور متن روی صفحه کادر بکشید. Esc یا کلیک راست لغو می‌کند.",
            ),
            history(
                card("۱۰ ترجمه آخر"),
                &cx.global::<FarsiYar>().translated,
                "هنوز ترجمه‌ای نشده است.",
            )
            .button("پاک کردن ترجمه‌ها", |cx| clear(cx, |app| &mut app.translated)),
        ]
    }

    fn keyboard(&self, cx: &App) -> Vec<Card> {
        let handle = |layout: isize| SharedString::from(format!("{:X}", layout as usize));
        let layouts: Options = win::keyboard_layouts()
            .into_iter()
            .map(|l| (handle(l), win::layout_label(l).into()))
            .collect();
        let pair = move |cx: &App| {
            let (a, b) = win::layout_pair(&cfg(cx).layouts);
            [handle(a), handle(b)]
        };
        let layout = |title: &'static str, i: usize| {
            let set = move |value: SharedString, cx: &mut App| {
                let mut chosen = pair(cx);
                chosen[i] = value;
                set_cfg(cx, |c| c.layouts = chosen.map(Into::into).into());
            };
            let field = SettingField::dropdown(layouts.clone(), move |cx| pair(cx)[i].clone(), set);
            SettingItem::new(title, field)
        };
        let ignored = cfg(cx).autoswitch_ignore.len();
        vec![
            card("چیدمان‌ها")
                .row(layout("چیدمان اول", 0))
                .row(layout("چیدمان دوم", 1))
                .row(switch!("عوض کردن چیدمان پس از تبدیل", switch_layout)),
            card("تشخیص خودکار چیدمان")
                .explained(
                    switch!("روشن", autoswitch),
                    "اگر کلمه در زبان چیدمان فعلی نباشد ولی شکل تبدیل‌شده‌اش در زبان دیگر باشد، با زدن \
                     فاصله تبدیل می‌شود. اگر بلافاصله میانبر تبدیل آخرین کلمه را بزنید، برمی‌گردد و آن \
                     کلمه دیگر تبدیل نمی‌شود.",
                )
                .row(number!("کمترین طول کلمه", autoswitch_min, 2., 8., 1.))
                .row(SettingItem::new(
                    format!("کلمه‌هایی که تبدیل نمی‌شوند: {}", persian_digits(ignored as i64)),
                    SettingField::render(|_, _, _| {
                        Button::new("clear").small().label("پاک کردن").on_click(|_, _, cx| {
                            set_cfg(cx, |c| c.autoswitch_ignore.clear());
                        })
                    }),
                )),
            card("اصلاح آخرین خط").explained(
                switch!("اصلاح املایی و تایپی با هوش مصنوعی", spell_ai),
                "با میانبر «اصلاح آخرین خط»، هر کلمه با چیدمانی نوشته می‌شود که آن را کلمه درست می‌کند، \
                 و بعد غلط‌های املایی و تایپی با «مدل اصلاح» صفحه تایپ صوتی درست می‌شوند. بی کلید API یا \
                 با این گزینه خاموش، فقط چیدمان اصلاح می‌شود. زدن دوباره میانبر، متن اصلی را برمی‌گرداند.",
            ),
            card("برنامه‌های مستثنا").explained(
                SettingItem::new(
                    "نام فایل‌های exe",
                    text_box(
                        "excluded_apps",
                        &[],
                        |c| c.excluded_apps.join(", "),
                        |c, text| {
                            let names = text.split(',').map(|s| s.trim().to_lowercase());
                            c.excluded_apps = names.filter(|s| !s.is_empty()).collect();
                        },
                    ),
                ),
                "در این برنامه‌ها تبدیل چیدمان کار نمی‌کند. نام‌ها را با ویرگول جدا کنید.",
            ),
        ]
    }

    fn snippet_page(&self, cx: &Context<Self>) -> Vec<Card> {
        let mut texts = card("متن‌ها");
        for (i, (short, full)) in self.snippets.iter().cloned().enumerate() {
            let this = cx.entity();
            texts = texts.element("کوته‌نوشت متن کامل", move |_, cx| {
                let this = this.clone();
                h_flex()
                    .flex_row_dir(cx)
                    .gap_2()
                    .child(Input::new(&short).w(px(140.)))
                    .child(div().flex_1().child(Textarea::new(&full).h(px(58.))))
                    .child(icon_button(("delete", i), IconName::Trash, "حذف").on_click(
                        move |_, _, cx| {
                            this.update(cx, |view, cx| {
                                view.snippets.remove(i);
                                view.save_snippets(cx);
                                cx.notify();
                            })
                        },
                    ))
            });
        }
        let this = cx.entity();
        let add = move |_: &mut Window, cx: &mut App| {
            let this = this.clone();
            let button = Button::new("add")
                .small()
                .icon(IconName::Plus)
                .label("افزودن متن")
                .on_click(move |_, window, cx| {
                    this.update(cx, |view, cx| {
                        view.add_snippet("", "", window, cx);
                        view.snippets
                            .last()
                            .unwrap()
                            .0
                            .update(cx, |s, cx| s.focus(window, cx));
                        cx.notify();
                    })
                });
            h_flex().flex_row_dir(cx).child(button)
        };
        vec![
            card("").text(
                "کوته‌نوشت را هر جای ویندوز تایپ کنید و فاصله بزنید تا متن کامل جایش بنشیند. با هر دو \
                 چیدمان کیبورد شناخته می‌شود. کلمه‌ای انتخاب کنید که معمولاً تایپ نمی‌کنید، مثلاً با یک \
                 نشانه در اولش. در برنامه‌های مستثنای صفحه چیدمان کیبورد کار نمی‌کند.",
            ),
            texts.element("افزودن متن", add),
        ]
    }

    fn add_snippet(
        &mut self,
        short: &str,
        full: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (short, full) = (short.to_string(), full.to_string());
        let short = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(";sig")
                .default_value(short)
        });
        let full = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("متنی که جای کوته‌نوشت نوشته می‌شود")
                .default_value(full)
        });
        let save = |view: &mut Self, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                view.save_snippets(cx);
            }
        };
        self._subscriptions.extend([
            cx.subscribe(&short, move |view, _, event, cx| save(view, event, cx)),
            cx.subscribe(&full, move |view, _, event, cx| save(view, event, cx)),
        ]);
        self.snippets.push((short, full));
    }

    fn save_snippets(&self, cx: &mut Context<Self>) {
        let texts = self.snippets.iter().map(|(short, full)| {
            (
                short.read(cx).value().trim().to_string(),
                full.read(cx).value().to_string(),
            )
        });
        let texts = texts
            .filter(|(short, full)| !short.is_empty() && !full.is_empty())
            .collect();
        set_cfg(cx, |c| c.snippets = texts);
    }

    fn date_page(&self, cx: &Context<Self>) -> Vec<Card> {
        let (cal, y, m, d) = self.date;
        let this = cx.entity();
        // a box of the date: its value now and what a new value changes
        let set = |change: fn(&mut Date, i64)| {
            let this = this.clone();
            move |value: i64, cx: &mut App| {
                this.update(cx, |view, cx| {
                    change(&mut view.date, value);
                    cx.notify();
                })
            }
        };
        let list = |title: &'static str, options: Options, now: i64, set: Setter| {
            let field = SettingField::scrollable_dropdown(
                options,
                move |_| now.to_string().into(),
                move |value, cx| set(value.parse().unwrap_or(1), cx),
            );
            SettingItem::new(title, field)
        };
        let modes = options([("0", "شمسی به میلادی"), ("1", "میلادی به شمسی")]);
        let months = numbers(1..=12, |m| {
            format!("{} - {}", persian_digits(m), cal.month_name(m))
        });
        let set_year = set(|date, y| date.1 = y);
        let year = SettingField::number_input(
            NumberFieldOptions {
                min: 1.,
                max: 9999.,
                step: 1.,
            },
            move |_| y as f64,
            move |y, cx| set_year(y as i64, cx),
        );
        let date = card("تاریخ")
            .row(list(
                "نوع تبدیل",
                modes,
                (cal == Calendar::Gregorian) as i64,
                // the same day in the other calendar
                Box::new(set(|date, gregorian| {
                    let (cal, y, m, d) = *date;
                    let day = cal.date(y, m, d).unwrap_or_else(dates::today);
                    *date = parts(
                        if gregorian == 1 {
                            Calendar::Gregorian
                        } else {
                            Calendar::Jalali
                        },
                        day,
                    );
                })),
            ))
            .row(list(
                "روز",
                numbers(1..=31, persian_digits),
                d,
                Box::new(set(|date, d| date.3 = d)),
            ))
            .row(list("ماه", months, m, Box::new(set(|date, m| date.2 = m))))
            .row(SettingItem::new("سال", year));
        let today = this.clone();
        let date =
            date.element("امروز", move |_, cx| {
                let today = today.clone();
                h_flex().flex_row_dir(cx).child(
                    Button::new("today")
                        .small()
                        .label("امروز")
                        .on_click(move |_, _, cx| {
                            today.update(cx, |view, cx| {
                                view.date = parts(view.date.0, dates::today());
                                cx.notify();
                            })
                        }),
                )
            });

        let info = match dates::describe(cal, y, m, d, dates::today()) {
            Ok(info) => info,
            Err(error) => {
                let error = card("نتیجه").element("نتیجه", move |_, cx| {
                    paragraph(error, cx).text_color(cx.theme().danger)
                });
                return vec![date, error];
            }
        };
        let row = |title: &'static str, text: String, copy: Option<String>| {
            let field = SettingField::render(move |_, _, cx| {
                h_flex()
                    .flex_row_dir(cx)
                    .gap_4()
                    .child(text.clone())
                    .children(copy.clone())
                    .children(copy.clone().map(|text| copy_button("copy", text)))
            });
            SettingItem::new(title, field)
        };
        let result = card("نتیجه")
            .row(row("تاریخ شمسی", info.fa_long, Some(info.fa)))
            .row(row("تاریخ میلادی", info.en_long, Some(info.en)))
            .row(row("فاصله تا امروز (سن)", info.distance, None))
            .row(row("برج فلکی", info.zodiac.into(), None))
            .row(row("سال کبیسه", info.leap, None));
        vec![date, result]
    }

    fn hotkey_page(&self, cx: &Context<Self>) -> Vec<Card> {
        let mut rows = card("");
        for (name, title) in ACTIONS {
            rows = rows.row(self.hotkey_row(name, title, cx));
            let refused = self.refused.as_ref().filter(|(n, _)| *n == name);
            let error = refused.map(|(_, text)| text.clone());
            if let Some(error) = error.or_else(|| hotkey_error(name, cx).map(Into::into)) {
                rows = rows.element(title, move |_, cx| {
                    paragraph(&error, cx)
                        .mt(px(-12.))
                        .text_color(cx.theme().danger)
                });
            }
        }
        vec![
            card("").text(
                "روی هر کادر کلیک کنید و کلیدها را بزنید. دکمه × (یا Backspace در کادر) کار را بدون \
                 میانبر می‌کند و دکمه کناری پیش‌فرض را برمی‌گرداند. Esc انصراف می‌دهد. لغو ضبط همیشه Esc \
                 است.",
            ),
            rows,
        ]
    }

    fn general(&self, cx: &Context<Self>) -> Vec<Card> {
        let this = cx.entity();
        // a text and a button that finds it out in the background
        let checked =
            |text: &SharedString, title: &'static str, check: fn(&Self, &mut Context<Self>)| {
                let (this, text) = (this.clone(), text.clone());
                SettingItem::new(
                    title,
                    SettingField::render(move |_, _, cx| {
                        let this = this.clone();
                        h_flex().flex_row_dir(cx).gap_3().child(text.clone()).child(
                            Button::new("check").small().label("بررسی").on_click(
                                move |_, _, cx| {
                                    this.update(cx, |view, cx| check(view, cx));
                                },
                            ),
                        )
                    }),
                )
            };
        let connection = checked(&self.connection, "آزمایش اتصال", |view, cx| {
            view.show_check(
                cx,
                |view, text| view.connection = text,
                |cfg| match api::check_connection(&cfg.api_base, &cfg.api_key) {
                    Ok(text) => (format!("✓ {text}"), None),
                    Err(e) => (
                        format!("✗ {}", e.chars().take(80).collect::<String>()),
                        None,
                    ),
                },
            )
        });
        let update = checked(&self.update, "نسخه تازه", |view, cx| {
            view.show_check(
                cx,
                |view, text| view.update = text,
                |_| match api::new_release() {
                    Ok(Some(release)) => {
                        (format!("نسخه {} منتشر شده است.", release.0), Some(release))
                    }
                    Ok(None) => ("✓ تازه‌ترین نسخه را دارید.".into(), None),
                    Err(_) => ("✗ بررسی انجام نشد.".into(), None),
                },
            )
        });
        let autostart = SettingField::switch(
            |_| win::startup_link().exists(),
            |on, cx| {
                if let Err(e) = win::set_autostart(&win::startup_link(), on) {
                    notify(cx, &format!("انجام نشد: {e}"));
                }
                cx.refresh_windows();
            },
        );
        let themes = options([
            ("auto", "هماهنگ با ویندوز"),
            ("light", "روشن"),
            ("dark", "تیره"),
        ]);
        let mut program = card("برنامه")
            .row(SettingItem::new("اجرا با روشن شدن ویندوز", autostart))
            .row(choice!("تم", theme, themes))
            .row(row_text("نسخه برنامه", env!("CARGO_PKG_VERSION")))
            .row(update);
        if let Some((version, link)) = cx.global::<FarsiYar>().release.clone() {
            program = program.element("دانلود نسخه تازه", move |_, _| {
                let link = link.clone();
                let button = Button::new("download")
                    .primary()
                    .small()
                    .label(format!("دانلود نسخه {version}"));
                button.on_click(move |_, _, cx| cx.open_url(&link))
            });
        }
        vec![
            card("اتصال API")
                .explained(
                    SettingItem::new(
                        "آدرس API",
                        text_box(
                            "api_base",
                            &[],
                            |c| c.api_base.clone(),
                            |c, url| {
                                if url.starts_with("http://") || url.starts_with("https://") {
                                    c.api_base = url.trim_end_matches('/').into();
                                }
                            },
                        ),
                    ),
                    "آدرس باید با https:// شروع شود.",
                )
                .row(text!("کلید API", api_key, &[]))
                .row(connection),
            program,
        ]
    }

    /// Runs `check` in the background and shows its text (and a page to download from).
    fn show_check(
        &self,
        cx: &mut Context<Self>,
        show: fn(&mut Self, SharedString),
        check: fn(&Config) -> (String, Option<api::Release>),
    ) {
        let config = cfg(cx).clone();
        let result = cx.background_spawn(async move { check(&config) });
        cx.spawn(async move |view, cx| {
            _ = view.update(cx, |view, cx| {
                show(view, "در حال بررسی…".into());
                cx.notify();
            });
            let (text, release) = result.await;
            _ = view.update(cx, |view, cx| {
                show(view, text.into());
                if release.is_some() {
                    cx.global_mut::<FarsiYar>().release = release;
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- window ----------

    pub fn new(page: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("جست‌وجو در تنظیمات"));
        let settings = cx.new(|cx| SettingsState::new(window, cx));
        let searching = cx.subscribe_in(&search, window, |view, search, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                let query = search.read(cx).value();
                view.settings
                    .update(cx, |state, cx| state.set_query(query, window, cx));
                cx.notify();
            }
        });
        let leaving = cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() {
                view.stop_editing(cx);
            }
        });
        let file_text = cx.new(|cx| TextareaState::new(window, cx));
        let editing = cx.subscribe(&file_text, |_, state, event, cx| {
            if matches!(event, InputEvent::Change) {
                let text = state.read(cx).value().to_string();
                if let Some(file) = &mut cx.global_mut::<FarsiYar>().file {
                    file.text = text;
                }
            }
        });
        let mut view = MainWindow {
            settings,
            search,
            file_text,
            snippets: vec![],
            date: parts(Calendar::Jalali, dates::today()),
            editing: None,
            refused: None,
            connection: "".into(),
            update: "".into(),
            _subscriptions: vec![searching, leaving, editing],
        };
        let snippets = cfg(cx).snippets.clone();
        for (short, full) in &snippets {
            view.add_snippet(short, full, window, cx);
        }
        if snippets.is_empty() {
            view.add_snippet("", "", window, cx);
        }
        view.show_file_text(window, cx);
        view.show_page(page, cx);
        view
    }

    pub fn show_page(&mut self, page: Option<&'static str>, cx: &mut Context<Self>) {
        let Some(page_ix) = page.and_then(|page| PAGES.iter().position(|p| p.0 == page)) else {
            return;
        };
        let index = SelectIndex {
            page_ix,
            group_ix: None,
        };
        self.settings
            .update(cx, |state, cx| state.set_selected_index(index, cx));
    }
}

type Page = (
    &'static str,
    IconName,
    fn(&MainWindow, &Context<MainWindow>) -> Vec<Card>,
);

const PAGES: [Page; 9] = [
    ("خانه", IconName::House, |v, cx| v.home(cx)),
    ("تایپ صوتی", IconName::Mic, |v, cx| v.dictation(cx)),
    ("فایل صوتی", IconName::AudioLines, |v, cx| {
        v.file_page(cx)
    }),
    ("ترجمه", IconName::Languages, |v, cx| v.translation(cx)),
    ("چیدمان کیبورد", IconName::Keyboard, |v, cx| {
        v.keyboard(cx)
    }),
    (
        "متن‌های آماده",
        IconName::TextQuote,
        |v, cx| v.snippet_page(cx),
    ),
    ("تبدیل تاریخ", IconName::CalendarDays, |v, cx| {
        v.date_page(cx)
    }),
    ("میانبرها", IconName::Command, |v, cx| {
        v.hotkey_page(cx)
    }),
    ("عمومی", IconName::Settings, |v, cx| v.general(cx)),
];

fn row_text(title: &'static str, text: &'static str) -> SettingItem {
    SettingItem::new(title, SettingField::render(move |_, _, _| text))
}

/// `day` as the date page keeps it.
fn parts(cal: Calendar, day: i64) -> Date {
    let (y, m, d) = cal.parts(day);
    (cal, y, m, d)
}

fn clear(cx: &mut App, history: fn(&mut FarsiYar) -> &mut History) {
    if let Err(e) = history(cx.global_mut::<FarsiYar>()).clear() {
        notify(cx, &format!("پاک نشد: {e}"));
    }
    cx.refresh_windows();
}

impl Render for MainWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.settings.read(cx).selected_index().page_ix;
        let query = self.search.read(cx).value().to_lowercase();
        let (mut pages, mut links) = (vec![], vec![]);
        for (i, (title, icon, cards)) in PAGES.iter().enumerate() {
            let cards = cards(self, cx);
            if query.is_empty() || cards.iter().any(|card| card.matches(&query)) {
                let link = SidebarMenuItem::new(*title).icon(*icon).active(i == shown);
                links.push(
                    link.on_click(
                        cx.listener(move |view, _, _, cx| view.show_page(Some(title), cx)),
                    ),
                );
            }
            let groups = cards.into_iter().map(Card::group);
            pages.push(SettingPage::new(*title).resettable(false).groups(groups));
        }
        let found = !links.is_empty();
        v_flex()
            .size_full()
            // not in the theme: the see-through recording indicator has the same root
            .when(!has_mica(), |view| {
                view.bg(rgb(if cx.theme().is_dark() {
                    0x202020
                } else {
                    0xF3F3F3
                }))
            })
            .text_sm()
            .text_color(cx.theme().foreground)
            .capture_any_mouse_down(cx.listener(|view, _, _, cx| view.stop_editing(cx)))
            .on_drop(cx.listener(|view, files: &ExternalPaths, _, cx| {
                if let Some(path) = files.paths().first().cloned() {
                    view.show_page(Some("فایل صوتی"), cx);
                    // later, because it changes this view
                    cx.defer(|cx| file_text::start(cx, path));
                }
            }))
            .child(TitleBar::new().child(h_flex().flex_1().flex_row_dir(cx).child("فارسی‌یار")))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .flex_row_dir(cx)
                    .child(
                        Sidebar::new("pages")
                            .w(px(210.))
                            .border_0()
                            .collapsible(false)
                            .header(
                                Input::new(&self.search)
                                    .small()
                                    .prefix(IconName::Search)
                                    .cleanable(true),
                            )
                            .child(SidebarMenu::new().children(links)),
                    )
                    .map(|this| {
                        if !found {
                            let none = "تنظیمی با این نام پیدا نشد.";
                            let middle = h_flex().flex_1().h_full().justify_center();
                            return this.child(middle.child(none));
                        }
                        // the kit always puts its own sidebar on the left, so that one gets no room
                        let settings = Settings::new("settings")
                            .state(&self.settings)
                            .searchable(false)
                            .sidebar_width(px(0.))
                            .sidebar_size_range(px(0.)..px(0.))
                            .with_group_variant(GroupBoxVariant::Fill)
                            .pages(pages);
                        this.child(div().flex_1().min_w_0().overflow_hidden().child(
                            // hides the line of that sidebar too
                            div().size_full().ml(px(-1.)).child(settings),
                        ))
                    }),
            )
            .child(
                StatusBar::new()
                    .left(status(cx))
                    .child("تغییرها خودکار ذخیره می‌شوند."),
            )
    }
}
