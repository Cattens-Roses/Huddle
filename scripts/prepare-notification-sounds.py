#!/usr/bin/env python3
"""Prepare Kenney Interface Sounds (1.0); pass its extracted directory.

Requires ffmpeg, numpy and scipy. No downloads or runtime dependencies.
"""
import argparse
import subprocess
import wave
from pathlib import Path

import numpy as np
from scipy.signal import butter, sosfilt

RATE = 48000
OUTPUT = Path(__file__).resolve().parent.parent / "assets/sounds/notifications"


def read(source, name):
    raw = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", str(source / "Audio" / name),
        "-f", "f32le", "-ac", "1", "-ar", str(RATE), "pipe:1",
    ])
    samples = np.frombuffer(raw, dtype="<f4").astype(np.float64)
    samples = sosfilt(butter(2, [100, 4500], btype="bandpass", fs=RATE, output="sos"), samples)
    active = np.flatnonzero(np.abs(samples) > np.max(np.abs(samples)) * 0.005)
    samples = samples[max(0, active[0] - 96):min(len(samples), active[-1] + 481)].copy()
    attack = min(144, len(samples))
    release = min(720, len(samples) // 3)
    samples[:attack] *= np.linspace(0, 1, attack)
    samples[-release:] *= np.linspace(1, 0, release)
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    source = parser.parse_args().source
    bank = {
        "chime": read(source, "confirmation_001.ogg"),
        "bell": read(source, "question_004.ogg"),
        "bubble": read(source, "drop_003.ogg"),
        "ping": read(source, "select_002.ogg"),
    }
    first, second = read(source, "drop_002.ogg"), read(source, "drop_003.ogg")
    offset = int(RATE * 0.14)
    double = np.zeros(max(len(first), offset + len(second)))
    double[:len(first)] += first
    double[offset:offset + len(second)] += second
    bank["warm"] = double
    OUTPUT.mkdir(parents=True, exist_ok=True)
    for name, samples in bank.items():
        peak = np.max(np.abs(samples))
        active = samples[np.abs(samples) > peak * 0.04]
        rms = np.sqrt(np.mean(active ** 2))
        samples *= min(0.085 / rms, 0.32 / peak)
        samples = np.pad(samples, (384, 1920))
        with wave.open(str(OUTPUT / f"{name}.wav"), "wb") as output:
            output.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
            output.writeframes(np.rint(samples * 32767).astype("<i2").tobytes())
        print(f"{name}: {len(samples) / RATE:.3f}s, peak {np.max(np.abs(samples)):.3f}")
    license_text = (source / "License.txt").read_text(encoding="utf-8")
    (OUTPUT / "LICENSE.txt").write_text(
        "\n".join(line.rstrip() for line in license_text.splitlines()).strip() + "\n",
        encoding="utf-8", newline="\n",
    )


if __name__ == "__main__":
    main()
