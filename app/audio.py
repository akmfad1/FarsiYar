"""Microphone recording and beeps."""
import io
import queue
import threading
import wave
import winsound

import numpy as np
import sounddevice as sd

SAMPLE_RATE = 16000


def to_wav(samples: np.ndarray) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SAMPLE_RATE)
        w.writeframes(samples.tobytes())
    return buf.getvalue()


def _mme_inputs():
    """(index, name) of each microphone, once (MME host API lists every device once)."""
    mme = next(i for i, h in enumerate(sd.query_hostapis()) if h["name"] == "MME")
    return [(i, d["name"]) for i, d in enumerate(sd.query_devices())
            if d["hostapi"] == mme and d["max_input_channels"] > 0 and "Mapper" not in d["name"]]


def input_devices():
    return [name for _, name in _mme_inputs()]


def beep(cfg, freq, ms):
    if cfg["beep"]:
        winsound.Beep(freq, ms)


class Recorder:
    def __init__(self):
        self.chunks = queue.Queue()
        self.stream = None
        self.level = 0.0  # 0..1, loudness of the latest chunk (for the indicator)

    def start(self, mic_name=""):
        """Open the mic and wait until audio really flows (Bluetooth mics need ~1 s)."""
        self.chunks = queue.Queue()
        first = threading.Event()
        device = next((i for i, n in _mme_inputs() if n == mic_name), None) if mic_name else None

        def callback(data, *_):
            self.chunks.put(data.copy())
            self.level = min(1.0, float(np.sqrt(np.mean(data.astype(np.float32) ** 2))) / 6000)
            first.set()

        self.stream = sd.InputStream(samplerate=SAMPLE_RATE, channels=1, dtype="int16",
                                     device=device, callback=callback)
        self.stream.start()
        first.wait(3)

    def stop(self) -> np.ndarray:
        self.stream.stop()
        self.stream.close()
        self.stream = None
        self.level = 0.0
        parts = []
        while not self.chunks.empty():
            parts.append(self.chunks.get())
        return np.concatenate(parts) if parts else np.zeros((0, 1), dtype="int16")
