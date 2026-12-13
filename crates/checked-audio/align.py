#!/usr/bin/env python3
"""Place PCM blocks on their original timeline using a gap map and AXIOM-0."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import wave

HERE = Path(__file__).resolve().parent


def build(exe, generated=None):
    """Use the packaged C export or build it from the surrounding checkout."""
    if generated is None:
        packaged = HERE / "advance_block.c"
        if packaged.is_file():
            generated = packaged.read_bytes()
        else:
            generated = subprocess.check_output(
                ["cargo", "run", "--locked", "-q", "--bin", "micro-axiom-0",
                 "--", "--emit-c", "advance_block"],
                cwd=HERE, input=(HERE / "advance.ax").read_bytes(), timeout=180)
    subprocess.run([os.environ.get("CC", "cc"), "-std=c99", "-O2", "-Wall",
                    "-Wextra", "-Werror", "-pedantic-errors", "timeline.c",
                    "-x", "c", "-", "-o", exe], cwd=HERE, input=generated,
                   check=True, timeout=60)


def place(exe, source, flags, destination, block):
    if block < 1 or block > 1_048_576:
        raise ValueError("invalid number of frames per block")
    if set(flags) - {"0", "1"}:
        raise ValueError("gap flags must be 0 or 1")
    with wave.open(str(source), "rb") as wav:
        channels, width, rate, frames = wav.getparams()[:4]
        if width != 2 or channels not in (1, 2) or not frames:
            raise ValueError("expected non-empty PCM16 mono or stereo WAV")
        if len(flags) != (frames + block - 1) // block:
            raise ValueError("expected one flag per received block including the final partial block")
        data = subprocess.check_output([exe], input=flags.encode("ascii"), timeout=60)
        slots = [int(value) for value in data.splitlines()]
        if len(slots) != len(flags):
            raise ValueError("incorrect number of destination slots")
        expected_frames = frames + flags.count("1") * block
        if expected_frames * channels * width > 0xffffffff - 36:
            raise ValueError("result exceeds WAV size limit")
        silence = bytes(block * channels * width)
        # Publish only a complete file. A hard link cannot overwrite an existing destination.
        with tempfile.TemporaryDirectory(dir=destination.parent) as tmp:
            new = Path(tmp) / "aligned.wav"
            with wave.open(str(new), "wb") as out:
                out.setparams((channels, width, rate, expected_frames, "NONE", "not compressed"))
                prev = 0
                remaining = frames
                for slot in slots:
                    if slot - prev not in (1, 2):
                        raise ValueError("invalid timeline increment")
                    if slot - prev == 2:
                        out.writeframesraw(silence)
                    n = min(block, remaining)
                    packet = wav.readframes(n)
                    if len(packet) != n * channels * width:
                        raise ValueError("truncated WAV")
                    out.writeframesraw(packet)
                    remaining -= n
                    prev = slot
                if out.tell() != expected_frames:
                    raise ValueError("unexpected output length")
            os.link(new, destination)
        return frames, expected_frames, rate


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("map", type=Path, help="0 = contiguous, 1 = one block missing immediately before this block")
    parser.add_argument("output", type=Path, help="new WAV path, must not already exist")
    parser.add_argument("--frames", type=int, required=True, help="frames per received block")
    args = parser.parse_args()
    try:
        flags = "".join(args.map.read_text(encoding="ascii").split())
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / "timeline"
            build(exe)
            before, after, rate = place(exe, args.source, flags, args.output, args.frames)
        print(f"{before} -> {after} frames at {rate} Hz, {flags.count('1')} gaps filled with silence")
    except (OSError, EOFError, ValueError, wave.Error, subprocess.SubprocessError) as error:
        parser.exit(1, f"alignment failed: {error}\n")


if __name__ == "__main__":
    main()
