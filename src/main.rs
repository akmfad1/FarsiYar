//! FarsiYar (فارسی‌یار): writing help for Persian from the tray, with global hotkeys.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod settings;
mod tray;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock, RwLockReadGuard};
use std::thread;

use farsiyar::config::{Config, History, Store};
use farsiyar::hotkeys::{Handlers, HotkeyError, Hotkeys, display};
use farsiyar::layoutfix::LayoutFixer;
use farsiyar::{api, win};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::base::LayoutDirection;
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use settings::MainWindow;
use tray::{Item, Tray};
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::core::{BOOL, w};

type Task = Box<dyn FnOnce(&mut App) + Send>;
static UI: OnceLock<UnboundedSender<Task>> = OnceLock::new();

/// Runs `task` on the UI thread; for the hook, worker and window procedure code.
pub fn on_ui(task: impl FnOnce(&mut App) + Send + 'static) {
    if let Some(ui) = UI.get() {
        _ = ui.unbounded_send(Box::new(task));
    }
}

pub struct FarsiYar {
    store: Arc<Store>,
    hotkeys: Hotkeys,
    /// Hotkeys of the last registration that failed
    pub hotkey_errors: HashMap<String, HotkeyError>,
    /// "Pause all hotkeys" from the tray
    pub paused: bool,
    /// While a hotkey box is edited: no hotkeys, and the hook sends the keys to the window
    editing_hotkey: Arc<AtomicBool>,
    pub dictated: History,
    pub translated: History,
    tray: Tray,
    window: Option<(AnyWindowHandle, WeakEntity<MainWindow>)>,
    colors: UISettings,
}

impl Global for FarsiYar {}

// ---------- settings ----------

pub fn cfg(cx: &App) -> RwLockReadGuard<'_, Config> {
    cx.global::<FarsiYar>().store.get()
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
    if let Err(e) = cx.global::<FarsiYar>().store.update(|c| *c = after) {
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

/// Mica follows this window attribute, which GPUI sets from the Windows theme only.
fn mica_mode(window: &Window, cx: &App) {
    let Ok(RawWindowHandle::Win32(handle)) =
        HasWindowHandle::window_handle(window).map(|h| h.as_raw())
    else {
        return;
    };
    let dark = BOOL::from(cx.theme().is_dark());
    unsafe {
        _ = DwmSetWindowAttribute(
            HWND(handle.hwnd.get() as _),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &raw const dark as _,
            size_of::<BOOL>() as u32,
        );
    }
}

// ---------- hotkeys ----------

fn run_hotkey(name: &str, layout: &Arc<LayoutFixer>) {
    let blocking = |action: fn(&LayoutFixer)| {
        let layout = layout.clone();
        thread::spawn(move || action(&layout));
    };
    match name {
        "convert_word" => blocking(|l| l.convert(false)),
        "convert_line" => blocking(|l| l.convert(true)),
        "convert_selection" => blocking(|l| l.convert_selection()),
        "fix_line" => blocking(|l| l.fix_line(|_| None)), // the AI spelling comes in phase 4
        "dates" => on_ui(open_dates),
        "toggle_hotkeys" => on_ui(toggle_paused),
        _ => on_ui(|cx| notify(cx, "این قابلیت هنوز در نسخه تازه ساخته نشده است.")),
    }
}

fn register_hotkeys(cx: &mut App) {
    let app = cx.global_mut::<FarsiYar>();
    let mut bindings = app.store.get().active_hotkeys();
    if app.editing_hotkey.load(Relaxed) {
        app.hotkeys.set_all(vec![]);
        return; // the errors of the last registration stay on screen
    }
    if app.paused {
        bindings.retain(|(name, _)| name == "toggle_hotkeys");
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

pub fn show_tray_menu(cx: &mut App) {
    let app = cx.global::<FarsiYar>();
    let tray = app.tray;
    let items: [Item; 7] = [
        Some(("تبدیل تاریخ", false, open_dates)),
        None,
        Some((
            "تشخیص خودکار چیدمان",
            app.store.get().autoswitch,
            |cx| set_cfg(cx, |c| c.autoswitch = !c.autoswitch),
        )),
        Some(("توقف همه میانبرها", app.paused, toggle_paused)),
        None,
        Some(("تنظیمات…", false, |cx| open_window(cx, None))),
        Some(("خروج", false, |cx| {
            cx.global::<FarsiYar>().tray.remove();
            cx.quit();
        })),
    ];
    // a task of its own, because the app must be free while the menu is open
    cx.spawn(async move |cx| match tray.menu(&items) {
        Ok(Some(action)) => cx.update(action),
        Ok(None) => {}
        Err(e) => eprintln!("tray menu: {e}"),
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
    let hotkeys = Hotkeys::start(move |own| Handlers {
        hotkey: {
            let layout = layout.clone();
            Box::new(move |name| run_hotkey(name, &layout))
        },
        mouse: {
            let layout = layout.clone();
            Box::new(move |event, _, _| layout.on_mouse(event))
        },
        key: Box::new(move |vk, down| {
            if editing.load(Relaxed) {
                let mods = win::held_mods().0;
                on_ui(move |cx| settings::hotkey_key(cx, (mods, vk), down));
            } else {
                layout.on_key(vk, down, &own.lock().unwrap());
            }
        }),
    });
    let colors = UISettings::new()?;
    colors.ColorValuesChanged(&TypedEventHandler::new(|_, _| {
        on_ui(apply_theme);
        Ok(())
    }))?;
    cx.set_global(FarsiYar {
        store,
        hotkeys,
        hotkey_errors: HashMap::new(),
        paused: false,
        editing_hotkey,
        dictated: History::open(&folder.join("history.json")),
        translated: History::open(&folder.join("translations.json")),
        tray: Tray::new()?,
        window: None,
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
        Ok(Some((version, _))) => on_ui(move |cx| {
            let text = format!("نسخه {version} منتشر شده است. از صفحه «عمومی» دریافت کنید.");
            notify(cx, &text)
        }),
        Ok(None) => {}
        Err(e) => eprintln!("update check failed: {e}"),
    });
    if cfg(cx).api_key.is_empty() {
        open_window(cx, Some("عمومی"));
    }
    Ok(())
}
