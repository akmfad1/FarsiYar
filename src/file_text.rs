//! Turns the sound of a file into text, piece by piece, with the model of voice typing.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;

use farsiyar::audio::SAMPLE_RATE;
use farsiyar::config::Config;
use farsiyar::sound_file::SoundFile;
use gpui_kit::*;

use crate::dictation::{missing_page, to_text};
use crate::{FarsiYar, cfg, notify, on_ui, open_window};

/// Two minutes: 5 MB for the API
const PIECE: usize = SAMPLE_RATE as usize * 120;

/// The last file.
pub struct FileText {
    pub path: PathBuf,
    pub text: String,
    /// Percent, 0 also if it is unknown; None at the end
    pub progress: Option<u32>,
    pub error: Option<String>,
    stopped: Arc<AtomicBool>,
}

impl FileText {
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into()
    }

    /// The thread ends after its piece; what it still finds is not shown.
    pub fn stop(&mut self) {
        self.stopped.store(true, Relaxed);
        self.progress = None;
        self.error = Some("متوقف شد.".into());
    }
}

pub fn choose(cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = chosen.await
            && let Some(path) = paths.into_iter().next()
        {
            cx.update(|cx| start(cx, path));
        }
    })
    .detach();
}

/// Does nothing while another file is being read.
pub fn start(cx: &mut App, path: PathBuf) {
    let running = |file: &FileText| file.progress.is_some();
    if cx.global::<FarsiYar>().file.as_ref().is_some_and(running) {
        return;
    }
    let cfg = cfg(cx).clone();
    if let Some(page) = missing_page(&cfg) {
        notify(cx, "اول مدل را دانلود کنید یا کلید API را بنویسید.");
        open_window(cx, Some(page));
        return;
    }
    let stopped = Arc::new(AtomicBool::new(false));
    cx.global_mut::<FarsiYar>().file = Some(FileText {
        path: path.clone(),
        text: String::new(),
        progress: Some(0),
        error: None,
        stopped: stopped.clone(),
    });
    changed(cx);
    thread::spawn(move || {
        let error = read(&cfg, &path, &stopped).err();
        update(&stopped, move |file, cx| {
            let message = match &error {
                Some(_) => format!("تبدیل {} کامل نشد.", file.name()),
                None => format!("متن {} آماده است.", file.name()),
            };
            file.progress = None;
            file.error = error;
            notify(cx, &message);
        });
    });
}

fn read(cfg: &Config, path: &Path, stopped: &Arc<AtomicBool>) -> Result<(), String> {
    let mut sound = SoundFile::open(path)?;
    let (seconds, mut done) = (sound.seconds, 0);
    while let Some(piece) = sound.next_piece(PIECE)? {
        if stopped.load(Relaxed) {
            return Ok(());
        }
        let text = to_text(cfg, &piece)?;
        done += piece.len();
        let part = done as f64 / SAMPLE_RATE as f64 / seconds;
        update(stopped, move |file, _| {
            if !text.is_empty() && !file.text.is_empty() {
                file.text.push(' ');
            }
            file.text.push_str(&text);
            if seconds > 0. {
                file.progress = Some((part * 100.).min(99.) as u32);
            }
        });
    }
    Ok(())
}

/// Changes the file on the UI thread, unless it was stopped.
fn update(
    stopped: &Arc<AtomicBool>,
    change: impl FnOnce(&mut FileText, &mut App) + Send + 'static,
) {
    let stopped = stopped.clone();
    on_ui(move |cx| {
        if stopped.load(Relaxed) {
            return;
        }
        if let Some(mut file) = cx.global_mut::<FarsiYar>().file.take() {
            change(&mut file, cx);
            cx.global_mut::<FarsiYar>().file = Some(file);
            changed(cx);
        }
    });
}

/// Shows the new text in the window.
fn changed(cx: &mut App) {
    if let Some((window, view)) = cx.global::<FarsiYar>().window.clone() {
        _ = window.update(cx, |_, window, cx| {
            _ = view.update(cx, |view, cx| view.show_file_text(window, cx));
        });
    }
    cx.refresh_windows();
}

/// Asks for a name and writes the text there.
pub fn save(cx: &mut App) {
    let Some(file) = &cx.global::<FarsiYar>().file else {
        return;
    };
    let folder = file.path.parent().unwrap_or(Path::new(""));
    let name = file.path.with_extension("txt");
    let name = name.file_name().unwrap_or_default().to_string_lossy();
    let (text, chosen) = (
        file.text.clone(),
        cx.prompt_for_new_path(folder, Some(&name)),
    );
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(path))) = chosen.await
            && let Err(e) = std::fs::write(path, text)
        {
            cx.update(|cx| notify(cx, &format!("فایل ذخیره نشد: {e}")));
        }
    })
    .detach();
}
