#!/usr/bin/env python3
"""Generate the ready-made sound files in assets/sounds.

Pure Python (no third-party packages). Every file is 44.1 kHz, 16-bit, mono
PCM WAV, normalised to 0.8 peak. Looping sounds are circularly crossfaded so
they repeat without a click. Run from the repository root:

    python3 assets/sounds/generate.py
"""

from __future__ import annotations

import math
import random
import struct
import wave
from pathlib import Path

SR = 44_100
TAU = math.tau
OUT = Path(__file__).resolve().parent
PEAK = 0.80


# --- Small DSP helpers -------------------------------------------------------

class Noise:
    def __init__(self, seed: int) -> None:
        self.rng = random.Random(seed)

    def white(self, count: int) -> list[float]:
        return [self.rng.uniform(-1.0, 1.0) for _ in range(count)]

    def pink(self, count: int) -> list[float]:
        """Paul Kellet's economy pink-noise filter."""
        out = []
        b0 = b1 = b2 = 0.0
        for x in self.white(count):
            b0 = 0.99765 * b0 + x * 0.0990460
            b1 = 0.96300 * b1 + x * 0.2965164
            b2 = 0.57000 * b2 + x * 1.0526913
            out.append((b0 + b1 + b2 + x * 0.1848) * 0.22)
        return out


def lowpass(samples: list[float], cutoff: float) -> list[float]:
    a = 1.0 - math.exp(-TAU * cutoff / SR)
    y = 0.0
    out = []
    for x in samples:
        y += a * (x - y)
        out.append(y)
    return out


def highpass(samples: list[float], cutoff: float) -> list[float]:
    low = lowpass(samples, cutoff)
    return [x - l for x, l in zip(samples, low)]


def bandpass(samples: list[float], low: float, high: float) -> list[float]:
    return lowpass(highpass(samples, low), high)


def normalize(samples: list[float], peak: float = PEAK) -> list[float]:
    mean = sum(samples) / max(1, len(samples))
    out = [s - mean for s in samples]
    top = max((abs(s) for s in out), default=1.0)
    if top < 1e-9:
        return out
    gain = peak / top
    return [s * gain for s in out]


def soft_clip(x: float, drive: float = 1.6) -> float:
    return math.tanh(x * drive) / math.tanh(drive)


def fade_edges(samples: list[float], fade_in: int = 441, fade_out: int = 1323) -> None:
    n = len(samples)
    for i in range(min(fade_in, n)):
        samples[i] *= i / max(1, fade_in)
    for i in range(min(fade_out, n)):
        samples[n - 1 - i] *= i / max(1, fade_out)


def circular(raw: list[float], length: int, xfade: int) -> list[float]:
    """Make a seamless loop: blend the tail over the head, output `length`."""
    if len(raw) < length + xfade:
        raise ValueError("raw buffer too short for loop crossfade")
    out = raw[:length]
    for i in range(xfade):
        a = i / xfade
        out[i] = raw[i] * a + raw[length + i] * (1.0 - a)
    return out


def write_wav(name: str, samples: list[float]) -> None:
    path = OUT / name
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        frames = bytearray()
        for s in samples:
            v = int(round(max(-1.0, min(1.0, s)) * 32767.0))
            frames += struct.pack("<h", v)
        w.writeframes(frames)
    print(f"wrote {path.name}: {len(samples) / SR:.2f} s, {path.stat().st_size} bytes")


def cyclic(freq: float, seconds: float) -> float:
    """Round a frequency so a whole number of cycles fit in the loop."""
    return round(freq * seconds) / seconds


# --- Individual sounds -------------------------------------------------------

def make_idle() -> list[float]:
    length_s, xfade_s = 3.0, 0.18
    length = int(length_s * SR)
    total = int((length_s + xfade_s) * SR)
    f0 = cyclic(28.5, length_s)
    harm = [1.0, 0.64, 0.46, 0.35, 0.26, 0.20, 0.15, 0.11, 0.08, 0.06, 0.04]
    phases = [0.0, 0.7, 2.1, 1.1, 3.3, 4.2, 0.3, 5.1, 2.7, 1.9, 4.8]
    noise = Noise(1101)
    exhaust = bandpass(noise.white(total), 70.0, 1100.0)
    rattle = bandpass(noise.white(total), 1700.0, 4300.0)
    out = []
    for i in range(total):
        t = i / SR
        lope = 0.5 + 0.5 * math.sin(TAU * cyclic(6.0, length_s) * t)
        phase = TAU * f0 * t + 0.10 * math.sin(TAU * cyclic(6.0, length_s) * t)
        value = 0.0
        for n, (a, p) in enumerate(zip(harm, phases), start=1):
            # Slight phase offset per harmonic for a mechanical, not synth, timbre.
            value += a * math.sin(phase * n + p)
        pulse = (0.5 + 0.5 * math.sin(TAU * f0 * t + 0.6)) ** 3
        fan = 0.035 * math.sin(TAU * cyclic(132.0, length_s) * t)
        fan += 0.018 * math.sin(TAU * cyclic(264.0, length_s) * t + 0.8)
        value = 0.42 * value * (0.78 + 0.22 * lope)
        value += 0.38 * exhaust[i] * (0.30 + 0.70 * pulse)
        value += 0.04 * rattle[i] * (0.5 + 0.5 * lope)
        value += fan
        out.append(value)
    out = circular(out, length, int(xfade_s * SR))
    return normalize(out)


def make_load() -> list[float]:
    length_s, xfade_s = 3.0, 0.18
    length = int(length_s * SR)
    total = int((length_s + xfade_s) * SR)
    f0 = cyclic(44.0, length_s)
    harm = [1.0, 0.72, 0.56, 0.43, 0.34, 0.27, 0.21, 0.16, 0.12, 0.09, 0.07, 0.05]
    phases = [0.0, 0.9, 2.4, 1.4, 3.7, 0.2, 5.0, 2.1, 4.4, 1.0, 3.0, 5.5]
    noise = Noise(2202)
    roar = bandpass(noise.white(total), 90.0, 1900.0)
    air = bandpass(noise.white(total), 2200.0, 6000.0)
    turbo_f = cyclic(860.0, length_s)
    out = []
    for i in range(total):
        t = i / SR
        phase = TAU * f0 * t + 0.14 * math.sin(TAU * cyclic(9.0, length_s) * t)
        value = 0.0
        for n, (a, p) in enumerate(zip(harm, phases), start=1):
            value += a * math.sin(phase * n + p)
        pulse = (0.5 + 0.5 * math.sin(TAU * f0 * t + 0.4)) ** 2
        turbo = 0.055 * math.sin(
            TAU * turbo_f * t + 0.8 * math.sin(TAU * cyclic(18.0, length_s) * t)
        )
        turbo += 0.026 * math.sin(TAU * 2.0 * turbo_f * t + 0.3)
        value = 0.38 * value
        value += 0.48 * roar[i] * (0.50 + 0.50 * pulse)
        value += 0.05 * air[i] * (0.4 + 0.6 * pulse)
        value += turbo
        out.append(value)
    out = circular(out, length, int(xfade_s * SR))
    # Add a little saturation for diesel punch, then normalise.
    out = [soft_clip(s * 1.15, 1.3) for s in out]
    return normalize(out)


def make_wind() -> list[float]:
    length_s, xfade_s = 4.0, 0.25
    length = int(length_s * SR)
    total = int((length_s + xfade_s) * SR)
    noise = Noise(3303)
    bed = bandpass(noise.pink(total), 45.0, 1600.0)
    rush = bandpass(noise.white(total), 900.0, 3600.0)
    whistle = bandpass(noise.white(total), 480.0, 680.0)
    g1 = cyclic(1.0 / 4.0 * 1.0, length_s)
    g2 = cyclic(0.75, length_s)
    g3 = cyclic(1.75, length_s)
    out = []
    for i in range(total):
        t = i / SR
        gust = 0.56 + 0.24 * math.sin(TAU * g1 * t) + 0.14 * math.sin(TAU * g2 * t + 1.2)
        gust += 0.06 * math.sin(TAU * g3 * t + 0.4)
        breath = 0.5 + 0.5 * math.sin(TAU * g2 * t + 2.0)
        value = 0.95 * bed[i] * gust
        value += 0.16 * rush[i] * (0.4 + 0.6 * gust)
        value += 0.20 * whistle[i] * gust * breath
        out.append(value)
    out = circular(out, length, int(xfade_s * SR))
    return normalize(out)


def make_squeal() -> list[float]:
    length_s, xfade_s = 2.0, 0.20
    length = int(length_s * SR)
    total = int((length_s + xfade_s) * SR)
    noise = Noise(4404)
    scrape = bandpass(noise.white(total), 1500.0, 5000.0)
    tones = [
        (cyclic(2050.0, length_s), 1.0, 0.0),
        (cyclic(2390.0, length_s), 0.72, 1.1),
        (cyclic(2980.0, length_s), 0.42, 2.3),
        (cyclic(3570.0, length_s), 0.24, 0.5),
        (cyclic(475.0, length_s), 0.16, 1.7),
    ]
    out = []
    for i in range(total):
        t = i / SR
        flutter = 1.0 + 0.045 * math.sin(TAU * cyclic(7.5, length_s) * t)
        value = 0.0
        for f, a, p in tones:
            value += a * math.sin(TAU * f * t + p + 0.35 * math.sin(TAU * cyclic(11.0, length_s) * t + p))
        scrape_mod = 0.45 + 0.55 * (0.5 + 0.5 * math.sin(TAU * cyclic(16.0, length_s) * t + 0.7))
        value = 0.34 * value * flutter + 0.24 * scrape[i] * scrape_mod
        out.append(value)
    out = circular(out, length, int(xfade_s * SR))
    return normalize(out)


def make_horn() -> list[float]:
    seconds = 1.8
    n = int(seconds * SR)
    # A five-chime freight horn, staggered slightly like real air horns.
    chimes = [233.08, 311.13, 369.99, 415.30, 466.16]
    starts = [0.025, 0.000, 0.016, 0.032, 0.018]
    levels = [0.72, 1.0, 0.86, 0.62, 0.78]
    harm = [1.0, 0.62, 0.44, 0.30, 0.20, 0.13, 0.08]
    rng = random.Random(5505)
    noise = [rng.uniform(-1.0, 1.0) for _ in range(n)]
    burst = bandpass(noise, 500.0, 3500.0)
    raw = [0.0] * n
    for ci, (f, start, level) in enumerate(zip(chimes, starts, levels)):
        for i in range(n):
            t = i / SR - start
            if t < 0.0:
                continue
            # Two slightly detuned reeds per chime give a moving, brassy beat.
            v = 0.0
            for detune, p in ((0.997, 0.3 * ci), (1.003, 1.7 + 0.2 * ci)):
                ph = TAU * f * detune * t + p
                for h, a in enumerate(harm, start=1):
                    v += a * math.sin(ph * h + 0.04 * h * math.sin(TAU * 5.2 * t + ci))
            raw[i] += level * 0.5 * v
    out = []
    for i in range(n):
        t = i / SR
        attack = min(1.0, t / 0.055)
        attack = attack * attack * (3.0 - 2.0 * attack)
        release = min(1.0, (seconds - t) / 0.28)
        env = attack * (release * release * (3.0 - 2.0 * release))
        # Small thump of air at the start and a faint breathy bed.
        air = (math.exp(-t * 28.0) * 0.9 + 0.08) * burst[i]
        value = soft_clip(raw[i] * 0.22 + air * 0.35, 1.5) * env
        out.append(value)
    fade_edges(out, 88, 440)
    return normalize(out)


def make_aws() -> list[float]:
    seconds = 1.0
    n = int(seconds * SR)
    out = [0.0] * n
    for start in (0.0, 0.50):
        for i in range(n):
            t = i / SR - start
            if t < 0.0 or t > 0.34:
                continue
            env = math.sin(math.pi * min(1.0, t / 0.34)) ** 0.55
            # Two reeds, 760 Hz and 960 Hz, with a little edge.
            v = 0.0
            for f, a, p in ((760.0, 0.55, 0.0), (960.0, 0.50, 0.8)):
                ph = TAU * f * t + p
                v += a * (
                    math.sin(ph)
                    + 0.38 * math.sin(2.0 * ph + 0.3)
                    + 0.18 * math.sin(3.0 * ph + 0.6)
                    + 0.08 * math.sin(4.0 * ph)
                )
            out[i] += env * soft_clip(v * 0.35, 1.3)
    fade_edges(out, 44, 880)
    return normalize(out)


def make_clack() -> list[float]:
    seconds = 0.55
    n = int(seconds * SR)
    rng = random.Random(6606)
    noise = [rng.uniform(-1.0, 1.0) for _ in range(n)]
    click = bandpass(noise, 700.0, 4200.0)
    out = []
    for i in range(n):
        t = i / SR
        value = 0.0
        for start, gain, pitch in ((0.0, 1.0, 1.0), (0.112, 0.86, 0.94)):
            u = t - start
            if u < 0.0:
                continue
            # Low wheel thump with a tiny downward pitch drop, plus metal ring.
            thump = math.exp(-u * 26.0) * (
                0.80 * math.sin(TAU * 62.0 * pitch * u + 0.5 * (1.0 - math.exp(-u * 40.0)))
                + 0.46 * math.sin(TAU * 94.0 * pitch * u)
            )
            ring = math.exp(-u * 24.0) * (
                0.20 * math.sin(TAU * 425.0 * pitch * u)
                + 0.15 * math.sin(TAU * 785.0 * pitch * u + 0.7)
                + 0.09 * math.sin(TAU * 1290.0 * pitch * u + 1.9)
            )
            bang = math.exp(-u * 55.0) * click[i] * 0.70
            value += gain * (thump + ring + bang)
        out.append(value)
    fade_edges(out, 22, 2205)
    return normalize(out)


def make_hum() -> list[float]:
    length_s, xfade_s = 3.0, 0.18
    length = int(length_s * SR)
    total = int((length_s + xfade_s) * SR)
    noise = Noise(7707)
    cooling = bandpass(noise.pink(total), 140.0, 2600.0)
    tones = [(100.0, 1.0, 0.0), (200.0, 0.52, 0.8), (300.0, 0.34, 1.7), (400.0, 0.22, 0.2),
             (500.0, 0.15, 2.5), (600.0, 0.12, 1.1), (700.0, 0.08, 3.0), (800.0, 0.06, 0.4)]
    tones = [(cyclic(f, length_s), a, p) for f, a, p in tones]
    whine = cyclic(1170.0, length_s)
    out = []
    for i in range(total):
        t = i / SR
        slow = 0.5 + 0.5 * math.sin(TAU * cyclic(1.5, length_s) * t)
        value = 0.0
        for f, a, p in tones:
            value += a * math.sin(TAU * f * t + p + 0.05 * slow)
        inverter = 0.11 * math.sin(TAU * whine * t + 0.7 * math.sin(TAU * cyclic(31.0, length_s) * t))
        inverter += 0.045 * math.sin(TAU * 2.0 * whine * t + 0.4 * math.sin(TAU * cyclic(31.0, length_s) * t))
        value = 0.33 * value + inverter + 0.25 * cooling[i] * (0.65 + 0.35 * slow)
        out.append(value)
    out = circular(out, length, int(xfade_s * SR))
    return normalize(out)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    makers = {
        "idle.wav": make_idle,
        "load.wav": make_load,
        "wind.wav": make_wind,
        "squeal.wav": make_squeal,
        "horn.wav": make_horn,
        "aws.wav": make_aws,
        "clack.wav": make_clack,
        "hum.wav": make_hum,
    }
    for name, maker in makers.items():
        write_wav(name, maker())


if __name__ == "__main__":
    main()
