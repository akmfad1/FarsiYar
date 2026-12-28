//! Recording from a microphone, beeps and playing speech.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, LazyLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Media::Core::MediaSource;
use windows::Media::Playback::MediaPlayer;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Diagnostics::Debug::Beep;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{PSTR, h};

use crate::win::microphones;

pub const SAMPLE_RATE: u32 = 16000;
/// Samples in 50 ms
const CHUNK: usize = SAMPLE_RATE as usize / 20;

/// Waits until the beep ends.
pub fn beep(frequency: u32, ms: u32) {
    unsafe { _ = Beep(frequency, ms) };
}

pub fn to_wav(samples: &[i16]) -> Vec<u8> {
    let size = samples.len() as u32 * 2;
    let mut wav = Vec::with_capacity(44 + size as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1u16, 1].map(u16::to_le_bytes).concat()); // PCM, one channel
    wav.extend(
        [SAMPLE_RATE, SAMPLE_RATE * 2]
            .map(u32::to_le_bytes)
            .concat(),
    );
    wav.extend([2u16, 16].map(u16::to_le_bytes).concat()); // bytes and bits of a sample
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    wav
}

/// Loudness of the last chunk, 0 to 1; written by the recording thread.
#[derive(Default)]
pub struct Level(AtomicU32);

impl Level {
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }

    fn set(&self, level: f32) {
        self.0.store(level.to_bits(), Relaxed);
    }
}

fn loudness(samples: &[i16]) -> f32 {
    let squares: f32 = samples.iter().map(|&s| (s as f32).powi(2)).sum();
    (squares / samples.len().max(1) as f32).sqrt() / 32768.
}

pub struct Recorder {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Vec<i16>>,
}

impl Recorder {
    /// Opens the microphone ("" or an unknown name: the default of Windows) and waits until sound
    /// really comes; a Bluetooth one needs about a second. `heard` gets the sound as it comes and must
    /// return fast.
    pub fn start(
        microphone: &str,
        level: Arc<Level>,
        mut heard: impl FnMut(&[i16]) + Send + 'static,
    ) -> Result<Self, String> {
        let device = microphones().iter().position(|name| name == microphone);
        let device = device.map_or(WAVE_MAPPER, |i| i as u32);
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, opened) = channel();
        let thread = thread::spawn({
            let stop = stop.clone();
            move || {
                let samples = record(device, &stop, &level, &ready, &mut heard);
                level.set(0.);
                samples.unwrap_or_else(|e| {
                    _ = ready.send(Err(e));
                    vec![]
                })
            }
        });
        match opened.recv_timeout(Duration::from_secs(3)) {
            Ok(Err(e)) => Err(e),
            _ => Ok(Recorder { stop, thread }),
        }
    }

    pub fn stop(self) -> Vec<i16> {
        self.stop.store(true, Relaxed);
        self.thread.join().unwrap_or_default()
    }
}

fn check(code: u32) -> Result<(), String> {
    if code == 0 {
        return Ok(());
    }
    let mut text = [0; 256];
    unsafe { waveInGetErrorTextW(code, &mut text) };
    let text = String::from_utf16_lossy(&text);
    Err(text.trim_end_matches('\0').into())
}

fn record(
    device: u32,
    stop: &AtomicBool,
    level: &Level,
    ready: &Sender<Result<(), String>>,
    heard: &mut dyn FnMut(&[i16]),
) -> Result<Vec<i16>, String> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let header_size = size_of::<WAVEHDR>() as u32;
    let mut buffers = [[0i16; CHUNK]; 8];
    let mut samples = vec![];
    unsafe {
        let filled = CreateEventW(None, false, false, None).map_err(|e| e.message())?;
        let mut input = HWAVEIN::default();
        let opened = waveInOpen(
            Some(&mut input),
            device,
            &format,
            Some(filled.0 as usize),
            None,
            CALLBACK_EVENT,
        );
        if let Err(e) = check(opened) {
            _ = CloseHandle(filled);
            return Err(e);
        }
        let mut headers = buffers.each_mut().map(|buffer| WAVEHDR {
            lpData: PSTR(buffer.as_mut_ptr().cast()),
            dwBufferLength: size_of_val(buffer) as u32,
            ..Default::default()
        });
        for header in &mut headers {
            waveInPrepareHeader(input, header, header_size);
            waveInAddBuffer(input, header, header_size);
        }
        let started = check(waveInStart(input));
        let mut next = 0;
        loop {
            let last = started.is_err() || stop.load(Relaxed);
            if last {
                waveInReset(input); // gives back all buffers, also the half-filled one
            } else {
                WaitForSingleObject(filled, 100);
            }
            while headers[next].dwFlags & WHDR_DONE != 0 {
                let header = &mut headers[next];
                let sound = &buffers[next][..header.dwBytesRecorded as usize / 2];
                samples.extend_from_slice(sound);
                heard(sound);
                if last {
                    header.dwFlags &= !WHDR_DONE;
                } else {
                    level.set(loudness(sound));
                    _ = ready.send(Ok(()));
                    waveInAddBuffer(input, header, header_size);
                }
                next = (next + 1) % headers.len();
            }
            if last {
                break;
            }
        }
        for header in &mut headers {
            waveInUnprepareHeader(input, header, header_size);
        }
        waveInClose(input);
        _ = CloseHandle(filled);
        started.map(|_| samples)
    }
}

/// Plays an MP3 in place of the one that is playing.
pub fn play(mp3: &[u8]) -> windows::core::Result<()> {
    static PLAYER: LazyLock<windows::core::Result<MediaPlayer>> = LazyLock::new(MediaPlayer::new);
    let player = PLAYER.as_ref().map_err(Clone::clone)?;
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(mp3)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    player.SetSource(&MediaSource::CreateFromStream(&stream, h!("audio/mpeg"))?)?;
    player.Play()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wav_file_has_its_sizes_in_the_header() {
        let wav = to_wav(&[1, -2]);
        assert_eq!(wav.len(), 48);
        assert_eq!(&wav[4..8], &40u32.to_le_bytes());
        assert_eq!(&wav[24..28], &16000u32.to_le_bytes());
        assert_eq!(&wav[40..], &[4, 0, 0, 0, 1, 0, 0xFE, 0xFF]);
    }

    #[test]
    fn loudness_is_between_silence_and_one() {
        assert_eq!(loudness(&[]), 0.);
        assert_eq!(loudness(&[0x4000, -0x4000]), 0.5);
        assert_eq!(loudness(&[i16::MIN; 4]), 1.);
    }
}
