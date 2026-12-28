//! The sound of a file in any format, also of a video: Windows (Media Foundation) reads most of them,
//! Symphonia the ones it does not know, above all Ogg Opus, the voice messages of Telegram and WhatsApp.
use std::collections::VecDeque;
use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::LazyLock;

use symphonia::core::audio::GenericAudioBufferRef;
use symphonia::core::codecs::audio::AudioDecoder;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::HSTRING;

use crate::audio::SAMPLE_RATE;

const SOUND: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// Samples in 20 ms
const MOMENT: usize = SAMPLE_RATE as usize / 50;
/// A piece is cut in one of its last 10 seconds.
const SEARCHED: usize = SAMPLE_RATE as usize * 10;

trait Source {
    /// The next samples, 16 kHz mono; empty only at the end of the file.
    fn read(&mut self) -> Result<Vec<i16>, String>;
}

pub struct SoundFile {
    source: Box<dyn Source>,
    /// Samples that belong to the next piece
    rest: Vec<i16>,
    ended: bool,
    /// 0 if the file does not tell it
    pub seconds: f64,
}

impl SoundFile {
    /// Belongs to the thread that opens it.
    pub fn open(path: &Path) -> Result<Self, String> {
        File::open(path).map_err(|e| format!("فایل باز نشد: {e}"))?;
        let (source, seconds): (Box<dyn Source>, f64) = match open_windows(path) {
            Ok((source, seconds)) => (Box::new(source), seconds),
            Err(e) if e.code() == MF_E_INVALIDSTREAMNUMBER => {
                return Err("این فایل صدا ندارد.".into());
            }
            Err(_) => {
                let (source, seconds) =
                    open_symphonia(path).ok_or("این نوع فایل پشتیبانی نمی‌شود یا فایل خراب است.")?;
                (Box::new(source), seconds)
            }
        };
        Ok(SoundFile {
            source,
            rest: vec![],
            ended: false,
            seconds,
        })
    }

    /// The next piece of at most `size` samples, cut where it is quiet; None after the last one.
    pub fn next_piece(&mut self, size: usize) -> Result<Option<Vec<i16>>, String> {
        while !self.ended && self.rest.len() <= size {
            let samples = self.source.read()?;
            self.ended = samples.is_empty();
            self.rest.extend(samples);
        }
        let end = if self.rest.len() <= size {
            self.rest.len()
        } else {
            quiet_place(&self.rest[..size])
        };
        let rest = self.rest.split_off(end);
        let piece = std::mem::replace(&mut self.rest, rest);
        Ok((!piece.is_empty()).then_some(piece))
    }
}

/// The middle of the quietest 300 ms near the end.
fn quiet_place(samples: &[i16]) -> usize {
    let start = samples.len().saturating_sub(SEARCHED);
    let loud: Vec<u64> = samples[start..]
        .chunks(MOMENT)
        .map(|part| part.iter().map(|&s| s.unsigned_abs() as u64).sum())
        .collect();
    let quietest = loud
        .windows(15)
        .enumerate()
        .min_by_key(|(_, part)| part.iter().sum::<u64>());
    quietest.map_or(samples.len(), |(i, _)| start + (i + 7) * MOMENT)
}

// ---------- Windows ----------

fn open_windows(path: &Path) -> windows::core::Result<(IMFSourceReader, f64)> {
    static STARTED: LazyLock<windows::core::Result<()>> =
        LazyLock::new(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) });
    unsafe {
        _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        STARTED.clone()?;
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(SOUND, true)?;
        let format = MFCreateMediaType()?;
        format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        format.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        for (key, value) in [
            (&MF_MT_AUDIO_NUM_CHANNELS, 1),
            (&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE),
            (&MF_MT_AUDIO_BITS_PER_SAMPLE, 16),
            (&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2),
            (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, SAMPLE_RATE * 2),
        ] {
            format.SetUINT32(key, value)?;
        }
        reader.SetCurrentMediaType(SOUND, None, &format)?;
        // in units of 100 ns
        let length = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .and_then(|length| u64::try_from(&length));
        Ok((reader, length.unwrap_or_default() as f64 / 1e7))
    }
}

impl Source for IMFSourceReader {
    fn read(&mut self) -> Result<Vec<i16>, String> {
        let next = || -> windows::core::Result<Vec<i16>> {
            let (mut flags, mut sample) = (0, None);
            loop {
                unsafe {
                    self.ReadSample(SOUND, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        return Ok(vec![]);
                    }
                    let Some(sample) = sample.take() else {
                        continue; // a gap
                    };
                    let buffer = sample.ConvertToContiguousBuffer()?;
                    let (mut data, mut size) = (std::ptr::null_mut(), 0);
                    buffer.Lock(&mut data, None, Some(&mut size))?;
                    let bytes = std::slice::from_raw_parts(data, size as usize);
                    let (pairs, _) = bytes.as_chunks::<2>();
                    let samples: Vec<i16> = pairs.iter().map(|b| i16::from_le_bytes(*b)).collect();
                    buffer.Unlock()?;
                    if !samples.is_empty() {
                        return Ok(samples);
                    }
                }
            }
        };
        next().map_err(|e| e.message())
    }
}

// ---------- Symphonia ----------

struct Symphonia {
    file: Box<dyn FormatReader>,
    track: u32,
    decoder: Box<dyn AudioDecoder>,
    resampler: Option<Resampler>,
}

/// None if the format is unknown.
fn open_symphonia(path: &Path) -> Option<(Symphonia, f64)> {
    let stream = MediaSourceStream::new(Box::new(File::open(path).ok()?), Default::default());
    let file = symphonia::default::get_probe()
        .probe(&Hint::new(), stream, Default::default(), Default::default())
        .ok()?;
    let (track, decoder) = decoder(&*file)?;
    let info = file.default_track(TrackType::Audio)?;
    let length = info
        .time_base?
        .calc_duration(info.duration.unwrap_or_default());
    let seconds = length.map_or(0., |time| time.as_secs_f64());
    let source = Symphonia {
        file,
        track,
        decoder,
        resampler: None,
    };
    Some((source, seconds))
}

fn decoder(file: &dyn FormatReader) -> Option<(u32, Box<dyn AudioDecoder>)> {
    static CODECS: LazyLock<CodecRegistry> = LazyLock::new(|| {
        let mut codecs = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut codecs);
        codecs.register_audio_decoder::<symphonia_opus::OpusDecoder>();
        codecs
    });
    let track = file.default_track(TrackType::Audio)?;
    let params = track.codec_params.as_ref()?.audio()?;
    let decoder = CODECS.make_audio_decoder(params, &Default::default());
    Some((track.id, decoder.ok()?))
}

impl Source for Symphonia {
    fn read(&mut self) -> Result<Vec<i16>, String> {
        loop {
            let packet = match self.file.next_packet() {
                Ok(Some(packet)) => packet,
                Ok(None) => break,
                // the file was cut off
                Err(Error::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof => break,
                // another recording follows in the same file
                Err(Error::ResetRequired) => {
                    (self.track, self.decoder) =
                        decoder(&*self.file).ok_or("ادامه فایل خوانده نشد.")?;
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            if packet.track_id != self.track {
                continue;
            }
            let sound = match self.decoder.decode(&packet) {
                Ok(sound) => sound,
                Err(Error::DecodeError(_) | Error::IoError(_)) => continue, // a damaged packet
                Err(e) => return Err(e.to_string()),
            };
            let rate = sound.spec().rate();
            if self.resampler.as_ref().is_none_or(|r| r.rate != rate) {
                self.resampler = Some(Resampler::new(rate).ok_or("نرخ نمونه‌برداری نادرست است.")?);
            }
            let samples = self.resampler.as_mut().unwrap().push(&mono(&sound));
            if !samples.is_empty() {
                return Ok(samples);
            }
        }
        let last = self.resampler.take().map(Resampler::finish);
        Ok(last.unwrap_or_default())
    }
}

fn mono(sound: &GenericAudioBufferRef) -> Vec<f32> {
    let channels = sound.spec().channels().count().max(1);
    let mut all: Vec<f32> = vec![];
    sound.copy_to_vec_interleaved(&mut all);
    all.chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Changes sound of any rate to 16 kHz with a windowed sinc filter.
struct Resampler {
    rate: u32,
    /// Output number n lies at the input n * down / up.
    up: usize,
    down: usize,
    /// The weights of the inputs around an output, for each of the `up` places between two inputs
    filters: Vec<Vec<f32>>,
    input: VecDeque<f32>,
    /// The place of the next output between two inputs, below `up`
    phase: usize,
}

impl Resampler {
    fn new(rate: u32) -> Option<Self> {
        if !(4000..=384_000).contains(&rate) {
            return None;
        }
        let (mut common, mut b) = (rate, SAMPLE_RATE);
        while b > 0 {
            (common, b) = (b, common % b);
        }
        let (up, down) = ((SAMPLE_RATE / common) as usize, (rate / common) as usize);
        // the lower one of the two rates decides which frequencies stay
        let scale = (up as f32 / down as f32).min(1.) * 0.95;
        let half = (24. / scale).ceil() as i32;
        let filters = (0..up).map(|phase| {
            let place = phase as f32 / up as f32;
            let weight = |i: i32| {
                let x = (i as f32 - place) * std::f32::consts::PI;
                let sinc = if x == 0. {
                    1.
                } else {
                    (x * scale).sin() / (x * scale)
                };
                sinc * (0.5 + 0.5 * (x / (half + 1) as f32).cos())
            };
            let weights: Vec<f32> = (-half..=half).map(weight).collect();
            let sum: f32 = weights.iter().sum();
            weights.into_iter().map(|w| w / sum).collect()
        });
        Some(Resampler {
            rate,
            up,
            down,
            filters: filters.collect(),
            input: vec![0.; half as usize].into(),
            phase: 0,
        })
    }

    fn push(&mut self, sound: &[f32]) -> Vec<i16> {
        self.input.extend(sound);
        let mut output = vec![];
        while self.input.len() >= self.filters[0].len() {
            let weights = &self.filters[self.phase];
            let sum: f32 = self.input.iter().zip(weights).map(|(s, w)| s * w).sum();
            output.push((sum * 32767.) as i16);
            self.phase += self.down;
            let passed = (self.phase / self.up).min(self.input.len());
            self.phase -= passed * self.up;
            self.input.drain(..passed);
        }
        output
    }

    fn finish(mut self) -> Vec<i16> {
        self.push(&vec![0.; self.filters[0].len() / 2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_cut_in_the_pause_near_its_end() {
        let mut sound = vec![1000; SAMPLE_RATE as usize * 30];
        sound[16_000..32_000].fill(0); // too far from the end
        sound[400_000..408_000].fill(10);
        assert!((402_000..406_000).contains(&quiet_place(&sound)));
        assert!(quiet_place(&[5; 100]) <= 100);
    }

    #[test]
    fn the_resampler_keeps_speech_and_drops_what_16_khz_cannot_hold() {
        for rate in [8000, 16000, 24000, 44100, 48000] {
            let tone = |frequency: f32| {
                let mut resampler = Resampler::new(rate).unwrap();
                let step = frequency * std::f32::consts::TAU / rate as f32;
                let sound: Vec<f32> = (0..rate).map(|i| (i as f32 * step).sin() * 0.5).collect();
                let mut output = vec![];
                for part in sound.chunks(960) {
                    output.extend(resampler.push(part));
                }
                output.extend(resampler.finish());
                // without the clicks at both ends
                let middle = &output[1000..15_000];
                let loud = middle.iter().map(|&s| (s as f32).powi(2)).sum::<f32>();
                (output.len(), (loud / 14_000.).sqrt() / 32767.)
            };
            let (length, loud) = tone(1000.);
            assert!(length.abs_diff(16_000) <= 1, "{rate}: {length}");
            assert!((loud - 0.3535).abs() < 0.005, "{rate}: {loud}");
            if rate > 20_000 {
                assert!(tone(10_000.).1 < 0.001, "{rate}");
            }
        }
        assert!(Resampler::new(0).is_none());
    }
}
