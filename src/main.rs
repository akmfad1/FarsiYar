//! FarsiYar (فارسی‌یار): writing help for Persian from the tray, with global hotkeys.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod dictation;
mod file_text;
mod ocr;
mod popup;
mod selbar;
mod settings;
mod translator;
mod tray;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock, RwLockReadGuard};
use std::thread;

use dictation::{Dictation, State};
use farsiyar::config::{Config, History, Store};
use farsiyar::hotkeys::{Handlers, HotkeyError, Hotkeys, Mouse, display};
use farsiyar::layoutfix::{LayoutFixer, is_modifier};
use farsiyar::{api, speech, win};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::base::LayoutDirection;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use settings::MainWindow;
use tray::{Item, Tray};
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::core::{BOOL, w};
use windows_version::OsVersion;

type Task = Box<dyn FnOnce(&mut App) + Send>;
static UI: OnceLock<UnboundedSender<Task>> = OnceLock::new();

/// Runs `task` on the UI thread; for the hook, worker and window procedure code.
pub fn on_ui(task: impl FnOnce(&mut App) + Send + 'static) {
    if let Some(ui) = UI.get() {
        _ = ui.unbounded_send(Box::new(task));
    }
}

/// What the hotkeys work with, also on other threads.
pub struct Services {
    store: Arc<Store>,
    layout: Arc<LayoutFixer>,
    pub dictation: Dictation,
}

pub struct FarsiYar {
    pub services: Arc<Services>,
    hotkeys: Hotkeys,
    /// Hotkeys of the last registration that failed
    pub hotkey_errors: HashMap<String, HotkeyError>,
    /// "Pause all hotkeys" from the tray
    pub paused: bool,
    /// While a hotkey box is edited: no hotkeys, and the hook sends the keys to the window
    editing_hotkey: Arc<AtomicBool>,
    /// Esc is a hotkey, only while recording, so other programs keep their Esc
    cancel_on: bool,
    pub dictated: History,
    pub translated: History,
    /// The sound file that was turned into text last
    pub file: Option<file_text::FileText>,
    tray: Tray,
    window: Option<(AnyWindowHandle, WeakEntity<MainWindow>)>,
    /// The recording indicator is open
    pub indicator: bool,
    /// The selection toolbar
    pub bar: Option<AnyWindowHandle>,
    /// The translation popup
    pub popup: Option<AnyWindowHandle>,
    /// The pictures of the monitors while a part is chosen for OCR
    pub overlays: Vec<AnyWindowHandle>,
    /// A release newer than this program
    pub release: Option<api::Release>,
    colors: UISettings,
}

impl Global for FarsiYar {}

// ---------- settings ----------

pub fn cfg(cx: &App) -> RwLockReadGuard<'_, Config> {
    cx.global::<FarsiYar>().services.store.get()
}

pub fn set_cfg(cx: &mut App, change: impl FnOnce(&mut Config)) {
    let before = cfg(cx).clone();
    let mut after = before.clone();
    change(&mut after);
    if after == before {
        return;
    }
    let (hotkeys, theme) = (
        after.active_hotkeys() != before.active_hotkeys(),
        after.theme != before.theme,
    );
    if let Err(e) = cx
        .global::<FarsiYar>()
        .services
        .store
        .update(|c| *c = after)
    {
        notify(cx, &format!("تنظیمات ذخیره نشد: {e}"));
    }
    if hotkeys {
        register_hotkeys(cx);
    }
    if theme {
        apply_theme(cx);
    }
    cx.refresh_windows();
}

/// Light or dark, and the accent colour, as in Windows; everything on Mica is see-through.
fn apply_theme(cx: &mut App) {
    let dark = match cfg(cx).theme.as_str() {
        "light" => false,
        "dark" => true,
        _ => ThemeMode::from(cx.window_appearance()).is_dark(),
    };
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let shade = if dark {
        UIColorType::AccentLight2
    } else {
        UIColorType::AccentDark1
    };
    let accent = cx.global::<FarsiYar>().colors.GetColorValue(shade);
    Theme::update(cx, |t| {
        t.font_family = "Vazirmatn".into();
        t.background = transparent_black();
        t.title_bar = transparent_black();
        t.title_bar_border = transparent_black();
        t.sidebar = transparent_black();
        t.status_bar = transparent_black();
        t.group_box = white().opacity(if dark { 0.05 } else { 0.7 });
        let tint = if dark { white() } else { black() };
        t.sidebar_accent = tint.opacity(0.07);
        t.border = tint.opacity(0.1);
        t.input = tint.opacity(0.15);
        if dark {
            t.button = tint.opacity(0.06);
            t.button_hover = tint.opacity(0.1);
            t.button_active = tint.opacity(0.04);
        }
        if let Ok(c) = accent {
            let accent: Hsla = rgb(u32::from_be_bytes([0, c.R, c.G, c.B])).into();
            t.primary = accent;
            t.primary_hover = accent.opacity(0.9);
            t.primary_active = accent.opacity(0.8);
            t.primary_foreground = if dark { black() } else { white() };
            t.ring = accent;
        }
    });
    tray::dark_menus(dark);
    if let Some((window, _)) = cx.global::<FarsiYar>().window.clone() {
        _ = window.update(cx, |_, window, cx| mica_mode(window, cx));
    }
}

/// Older Windows has no Mica: the window must paint its own background there.
pub fn has_mica() -> bool {
    OsVersion::current() >= OsVersion::new(10, 0, 0, 22621)
}

/// Mica follows this window attribute, which GPUI sets from the Windows theme only.
fn mica_mode(window: &Window, cx: &App) {
    let Some(hwnd) = popup::hwnd(window) else {
        return;
    };
    let dark = BOOL::from(cx.theme().is_dark());
    unsafe {
        _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &raw const dark as _,
            size_of::<BOOL>() as u32,
        );
    }
}

// ---------- hotkeys ----------

/// Does what a hotkey, a tray entry or a button of the toolbar asks for.
pub fn run_action(name: &str, services: &Arc<Services>) {
    let blocking = |action: fn(&Services)| {
        let services = services.clone();
        thread::spawn(move || action(&services));
    };
    match name {
        "dictate" => blocking(|s| s.dictation.toggle()),
        "cancel" => blocking(|s| s.dictation.cancel()),
        "translate" => blocking(|_| translator::with_selection(translator::open_text)),
        "translate_replace" => {
            blocking(|_| translator::with_selection(translator::translate_replace))
        }
        "text_menu" => blocking(|_| translator::with_selection(translator::text_menu)),
        "speak" => {
            blocking(|_| translator::with_selection(|cx, _, text| translator::speak(cx, &text)))
        }
        "translate_window" => on_ui(translator::open_empty),
        "ocr" => on_ui(ocr::start),
        "convert_word" => blocking(|s| s.layout.convert(false)),
        "convert_line" => blocking(|s| s.layout.convert(true)),
        "convert_selection" => blocking(|s| s.layout.convert_selection()),
        "fix_line" => blocking(|s| s.layout.fix_line(|text| fix_spelling(s, text))),
        "dates" => on_ui(open_dates),
        "toggle_hotkeys" => on_ui(toggle_paused),
        _ => {}
    }
}

/// The AI part of the line fix; None if it is off or failed.
fn fix_spelling(services: &Services, text: &str) -> Option<String> {
    let cfg = services.store.get().clone();
    if !cfg.spell_ai || cfg.api_key.is_empty() {
        return None;
    }
    let fixed = services
        .dictation
        .busy_while(|| api::fix_spelling(&cfg, text));
    fixed
        .map_err(|e| translator::failed("اصلاح املایی انجام نشد", &e))
        .ok()
}

/// Esc cancels a recording.
fn register_cancel(cx: &mut App, on: bool) {
    let app = cx.global_mut::<FarsiYar>();
    if app.cancel_on != on {
        app.cancel_on = on;
        register_hotkeys(cx);
    }
}

fn register_hotkeys(cx: &mut App) {
    let app = cx.global_mut::<FarsiYar>();
    let mut bindings = app.services.store.get().active_hotkeys();
    if app.editing_hotkey.load(Relaxed) {
        app.hotkeys.set_all(vec![]);
        return; // the errors of the last registration stay on screen
    }
    if app.paused {
        bindings.retain(|(name, _)| name == "toggle_hotkeys");
    }
    if app.cancel_on {
        bindings.push(("cancel".into(), "esc".into()));
    }
    app.hotkey_errors = app.hotkeys.set_all(bindings);
}

pub fn set_editing_hotkey(cx: &mut App, on: bool) {
    let app = cx.global::<FarsiYar>();
    if app.editing_hotkey.swap(on, Relaxed) != on {
        register_hotkeys(cx);
        cx.refresh_windows();
    }
}

fn toggle_paused(cx: &mut App) {
    let app = cx.global_mut::<FarsiYar>();
    app.paused = !app.paused;
    let message = if app.paused {
        "میانبرها متوقف شدند."
    } else {
        "میانبرها دوباره فعال شدند."
    };
    register_hotkeys(cx);
    notify(cx, message);
    cx.refresh_windows();
}

// ---------- tray and window ----------

pub fn notify(cx: &App, message: &str) {
    cx.global::<FarsiYar>().tray.notify(message);
}

/// A click on a notification: a new release is downloaded from the page «عمومی».
pub fn notice_clicked(cx: &mut App) {
    let page = cx.global::<FarsiYar>().release.is_some();
    open_window(cx, page.then_some("عمومی"));
}

pub fn show_tray_menu(cx: &mut App) {
    let app = cx.global::<FarsiYar>();
    let cfg = app.services.store.get();
    let action = |title, name: &'static str| {
        let services = app.services.clone();
        Item::new(title, move |_| run_action(name, &services))
    };
    let record = if app.services.dictation.state() == State::Recording {
        "توقف ضبط"
    } else {
        "شروع ضبط"
    };
    let items = vec![
        action(record, "dictate"),
        action("پنجره ترجمه", "translate_window"),
        action("خواندن متن از صفحه (OCR)", "ocr"),
        action("تبدیل تاریخ", "dates"),
        Item::Menu("متن‌های اخیر", recent_texts(&app.dictated)),
        Item::Line,
        Item::checked(
            "اصلاح کلمه‌های لاتین",
            cfg.fix_latin,
            |cx| set_cfg(cx, |c| c.fix_latin = !c.fix_latin),
        ),
        Item::checked("بوق شروع و پایان ضبط", cfg.beep, |cx| {
            set_cfg(cx, |c| c.beep = !c.beep)
        }),
        Item::checked(
            "تشخیص خودکار چیدمان",
            cfg.autoswitch,
            |cx| set_cfg(cx, |c| c.autoswitch = !c.autoswitch),
        ),
        Item::checked("توقف همه میانبرها", app.paused, toggle_paused),
        Item::Line,
        Item::new("تنظیمات…", |cx| open_window(cx, None)),
        Item::new("خروج", |cx| {
            cx.global::<FarsiYar>().tray.remove();
            cx.quit();
        }),
    ];
    drop(cfg);
    show_menu(cx, items, true);
}

/// The last dictated texts; choosing one copies it.
fn recent_texts(history: &History) -> Vec<Item> {
    let texts = history
        .items
        .iter()
        .filter_map(|entry| entry["text"].as_str());
    let items: Vec<_> = texts
        .map(|text| {
            let text = text.to_string();
            let mut title = text.replace(['\n', '\t'], " ");
            if let Some((end, _)) = title.char_indices().nth(60) {
                title.truncate(end);
                title.push('…');
            }
            Item::new(title, move |cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                popup::toast(cx, "کپی شد");
            })
        })
        .collect();
    if items.is_empty() {
        vec![Item::Note("هنوز متنی نیست")]
    } else {
        items
    }
}

/// Shows a menu at the mouse and runs the chosen entry.
pub fn show_menu(cx: &mut App, items: Vec<Item>, focus: bool) {
    let tray = cx.global::<FarsiYar>().tray;
    // a task of its own, because the app must be free while the menu is open
    cx.spawn(async move |cx| match tray.menu(items, focus) {
        Ok(Some(action)) => cx.update(action),
        Ok(None) => {}
        Err(e) => eprintln!("menu: {e}"),
    })
    .detach();
}

fn open_dates(cx: &mut App) {
    open_window(cx, Some("تبدیل تاریخ"));
}

/// Shows the window, on `page` if one is given.
pub fn open_window(cx: &mut App, page: Option<&'static str>) {
    if let Some((window, view)) = cx.global::<FarsiYar>().window.clone() {
        let shown = window.update(cx, |_, window, cx| {
            window.activate_window();
            _ = view.update(cx, |view, cx| view.show_page(page, cx));
        });
        if shown.is_ok() {
            return;
        }
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(920.), px(680.)), cx)),
        window_min_size: Some(size(px(720.), px(480.))),
        window_background: WindowBackgroundAppearance::MicaBackdrop,
        ..TitleBar::window_options()
    };
    let window = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title("فارسی‌یار");
        mica_mode(window, cx);
        cx.new(|cx| MainWindow::new(page, window, cx))
    });
    cx.spawn(async move |cx| {
        let (window, view) = window.await?;
        cx.update(|cx| cx.global_mut::<FarsiYar>().window = Some((window, view.downgrade())));
        Result::<()>::Ok(())
    })
    .detach_and_log_err(cx);
}

fn main() {
    // one instance only, so the hotkeys are not registered twice; a debug build runs beside the
    // installed version
    let mutex = if cfg!(debug_assertions) {
        "FarsiYarDebug"
    } else {
        "FarsiYarSingleInstance"
    };
    if !win::first_instance(mutex) {
        return;
    }
    unsafe { _ = SetCurrentProcessExplicitAppUserModelID(w!("FarsiYar")) };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::Explicit)
        .run(|cx| {
            if let Err(e) = start(cx) {
                win::alert(&format!("فارسی‌یار اجرا نشد: {e}"));
                cx.quit();
            }
        });
}

fn start(cx: &mut App) -> Result<()> {
    gpui_kit::init(cx);
    let font = |bytes: &'static [u8]| Cow::Borrowed(bytes);
    cx.text_system().add_fonts(vec![
        font(include_bytes!("../assets/fonts/Vazirmatn-Regular.ttf")),
        font(include_bytes!("../assets/fonts/Vazirmatn-Medium.ttf")),
        font(include_bytes!("../assets/fonts/Vazirmatn-SemiBold.ttf")),
        font(include_bytes!("../assets/fonts/Vazirmatn-Bold.ttf")),
    ])?;
    LayoutDirection::Rtl.set_global(cx);
    let (sender, mut tasks) = unbounded::<Task>();
    _ = UI.set(sender);
    cx.spawn(async move |cx| {
        while let Some(task) = tasks.next().await {
            cx.update(task);
        }
    })
    .detach();

    // the settings are next to the program
    let folder: PathBuf = std::env::current_exe()?.with_file_name("");
    let store = Arc::new(Store::open(&folder.join("config.json"))?);
    let layout = LayoutFixer::start(store.clone());
    let editing_hotkey = Arc::new(AtomicBool::new(false));
    let editing = editing_hotkey.clone();
    let services = Arc::new(Services {
        dictation: Dictation::new(store.clone()),
        store,
        layout: layout.clone(),
    });
    let for_hotkeys = services.clone();
    let (for_mouse, for_keys) = (services.clone(), services.clone());
    let hotkeys = Hotkeys::start(move |own| Handlers {
        hotkey: Box::new(move |name| run_action(name, &for_hotkeys)),
        mouse: {
            let (layout, selection) = (layout.clone(), selbar::watcher());
            Box::new(move |event, x, y| {
                layout.on_mouse(event);
                selection(event, x, y);
                if event != Mouse::LeftUp {
                    for_mouse.dictation.caret_moved();
                    tray::close_quiet_menu(Some((x, y)));
                }
            })
        },
        key: Box::new(move |key| {
            if key.down {
                selbar::on_key();
                tray::close_quiet_menu(None);
                let combo = (win::held_mods().0, key.vk);
                if !is_modifier(key.vk) && !own.lock().unwrap().contains(&combo) {
                    for_keys.dictation.caret_moved();
                }
            }
            if editing.load(Relaxed) {
                let mods = win::held_mods().0;
                on_ui(move |cx| settings::hotkey_key(cx, (mods, key.vk), key.down));
                false
            } else {
                layout.on_key(key, &own)
            }
        }),
    });
    let colors = UISettings::new()?;
    colors.ColorValuesChanged(&TypedEventHandler::new(|_, _| {
        on_ui(apply_theme);
        Ok(())
    }))?;
    cx.set_global(FarsiYar {
        services,
        hotkeys,
        hotkey_errors: HashMap::new(),
        paused: false,
        editing_hotkey,
        cancel_on: false,
        dictated: History::open(&folder.join("history.json")),
        translated: History::open(&folder.join("translations.json")),
        file: None,
        tray: Tray::new()?,
        window: None,
        indicator: false,
        bar: None,
        popup: None,
        overlays: vec![],
        release: None,
        colors,
    });
    apply_theme(cx);
    register_hotkeys(cx);
    let failed: Vec<_> = {
        let (app, cfg) = (cx.global::<FarsiYar>(), cfg(cx));
        let names = app.hotkey_errors.keys();
        names.map(|name| display(&cfg.hotkeys[name])).collect()
    };
    if !failed.is_empty() {
        notify(
            cx,
            &format!("این میانبرها ثبت نشدند: {}", failed.join("، ")),
        );
    }

    // the keys pressed in a hotkey box do nothing else in the window
    cx.intercept_keystrokes(|_, _, cx| {
        if cx.global::<FarsiYar>().editing_hotkey.load(Relaxed) {
            cx.stop_propagation();
        }
    })
    .detach();
    cx.on_window_closed(|cx, _| set_editing_hotkey(cx, false))
        .detach();
    thread::spawn(|| match api::new_release() {
        Ok(Some(release)) => on_ui(move |cx| {
            let version = &release.0;
            let text = format!("نسخه {version} منتشر شده است. برای دانلود اینجا کلیک کنید.");
            notify(cx, &text);
            cx.global_mut::<FarsiYar>().release = Some(release);
            cx.refresh_windows();
        }),
        Ok(None) => {}
        Err(e) => eprintln!("update check failed: {e}"),
    });
    if cfg(cx).api_key.is_empty() && cfg(cx).model != speech::MODEL {
        open_window(cx, Some("عمومی"));
    }
    Ok(())
}
