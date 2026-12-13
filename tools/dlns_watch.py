"""Sample the DLNS #68 16:9 player HUD. No frame or audio exports."""

import argparse
import subprocess
from pathlib import Path

import numpy as np

CENTERS = [374 + i * 88 for i in range(6)] + [1106 + i * 88 for i in range(6)]
WIDTH, HEIGHT, TOP = 854, 60, 24
SIZE = WIDTH * HEIGHT * 3


def region(batch, left, right, y0, y1):
    return batch[
        :,
        round(y0 * 480 / 1080) - TOP : round(y1 * 480 / 1080) - TOP,
        round(left * WIDTH / 1920) : round(right * WIDTH / 1920),
    ].astype(np.int16)


def color(box, left):
    r, g, b = box.transpose(3, 0, 1, 2)
    if left:
        return (r >= 144) & (r - g >= 32) & (g - b >= 42)
    return (b >= 136) & (b - g >= 33) & (g - r >= 11)


def features(batch):
    rows = []
    for i, x in enumerate(CENTERS):

        def mask(a, b, y0, y1, x=x, i=i):
            box = region(batch, x + a, x + b, y0, y1)
            return color(box, i < 6).mean(axis=(1, 2))

        # Streak badges and eyes below the portraits do not identify the POV.
        edges = (mask(-37, -24, 63, 83) + mask(24, 37, 63, 83)) / 2
        tag = mask(-14, 14, 157, 179)
        box = region(batch, x - 21, x + 21, 107, 134)
        r, g, b = box.transpose(3, 0, 1, 2)
        red = ((r > 124) & (r - g > 66) & (r - b > 69)).mean(axis=(1, 2))
        rows.append(np.stack([edges, tag, red, box.mean(axis=(1, 2, 3)) / 255], axis=1))
    # Clocks are tiny at 480p. Store normalized vectors for matching, not OCR text.
    clock = region(batch, 932, 988, 78, 93).mean(axis=3).reshape(len(batch), -1)
    return np.stack(rows, axis=1).astype("f"), clock.astype("f")


def sample(video, start, duration, hz):
    cmd = [
        "ffmpeg",
        "-v",
        "error",
        "-xerror",
        "-nostdin",
        "-ss",
        str(start),
        "-i",
        str(video),
        "-t",
        str(duration),
        "-an",
        "-sn",
        "-vf",
        f"fps={hz},scale=854:480,crop=854:60:0:24,format=rgb24",
        "-f",
        "rawvideo",
        "pipe:1",
    ]
    blocks = []
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
        while data := proc.stdout.read(128 * SIZE):
            if len(data) % SIZE:
                raise ValueError("incomplete raw frame")
            blocks.append(
                features(np.frombuffer(data, np.uint8).reshape(-1, HEIGHT, WIDTH, 3))
            )
        if proc.wait():
            raise RuntimeError(f"ffmpeg exited {proc.returncode} at {start}")
    if not blocks:
        raise ValueError("empty video segment")
    return tuple(np.concatenate(part) for part in zip(*blocks))


def detect(roi):
    score, tags = roi[:, :, 0], roi[:, :, 1]
    strength = np.sort(score, axis=1)
    margin = strength[:, -1] - strength[:, -2]
    hud = (tags >= 0.24).sum(axis=1) >= 7
    certain = hud & (strength[:, -1] >= 0.43) & (margin >= 0.22)
    return np.where(certain, score.argmax(axis=1) + 1, 0), hud, margin


def signatures(video, start, duration, hz):
    """High frequency features of SPECTATING text, for a second POV signal."""
    cmd = [
        "ffmpeg",
        "-v",
        "error",
        "-nostdin",
        "-xerror",
        "-ss",
        str(start),
        "-i",
        str(video),
        "-t",
        str(duration),
        "-an",
        "-sn",
        "-vf",
        f"fps={hz},scale=854:480,crop=96:12:754:38,format=gray",
        "-f",
        "rawvideo",
        "pipe:1",
    ]
    raw = subprocess.check_output(cmd)
    if abs(len(raw) / (12 * 96) - duration * hz) > 1:
        raise ValueError(f"wrong name track length at {start}")
    pixels = np.frombuffer(raw, np.uint8).reshape(-1, 12, 96).astype("f")
    white = np.maximum(0, pixels - 140)
    return np.diff(white, axis=1).reshape(len(white), -1).astype("int8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("video", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--start", type=int, default=0)
    parser.add_argument("--seconds", type=float, required=True)
    parser.add_argument("--hz", type=int, default=4)
    parser.add_argument("--names", action="store_true")
    args = parser.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    for start in range(args.start, args.start + int(np.ceil(args.seconds)), 600):
        length = min(args.start + args.seconds - start, 600)
        dest = args.out / f"{start:05d}.npz"
        if args.names:
            sig = signatures(args.video, start, length, args.hz)
            np.savez(dest, signature=sig, start=start, hz=args.hz)
            print(start, len(sig), flush=True)
            continue
        roi, clock = sample(args.video, start, length, args.hz)
        if abs(len(roi) - length * args.hz) > 1:
            raise ValueError(f"wrong length at {start}: {len(roi)}")
        np.savez(dest, roi=roi, clock=clock, start=start, hz=args.hz)
        pov, hud, _ = detect(roi)
        print(start, len(pov), hud.sum(), (pov > 0).sum(), flush=True)


if __name__ == "__main__":
    main()
