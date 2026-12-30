#!/usr/bin/env python3
import argparse
import math

from PIL import Image


def read_image(path):
    with Image.open(path) as image:
        return image.convert("RGBA")


def check_reveal(old, new, frame, cx, cy, radius):
    if old.size != new.size or old.size != frame.size:
        raise ValueError("capture sizes must be identical")
    if not all(map(math.isfinite, (cx, cy, radius))) or radius < 0:
        raise ValueError("center and nonnegative radius must be finite")

    width, height = frame.size
    old_px, new_px, actual = old.load(), new.load(), frame.load()
    counts = {"outside": 0, "inside": 0}
    failures = dict.fromkeys(counts, 0)
    examples = []
    radius_squared = radius**2
    for y in range(height):
        for x in range(width):
            dx, dy = abs(x + 0.5 - cx), abs(y + 0.5 - cy)
            if max(dx - 0.5, 0) ** 2 + max(dy - 0.5, 0) ** 2 > radius_squared:
                side, expected = "outside", old_px[x, y]
            elif (dx + 0.5) ** 2 + (dy + 0.5) ** 2 < radius_squared:
                side, expected = "inside", new_px[x, y]
            else:
                continue
            counts[side] += old_px[x, y] != new_px[x, y]
            if actual[x, y] != expected:
                failures[side] += 1
                if len(examples) < 8:
                    examples.append((side, x, y, actual[x, y], expected))
    return counts, failures, examples


def main():
    parser = argparse.ArgumentParser(
        description="Compare a partial theme reveal with its old and new settled captures."
    )
    parser.add_argument("old")
    parser.add_argument("new")
    parser.add_argument("frame")
    parser.add_argument("cx", type=float, help="center x in physical pixels")
    parser.add_argument("cy", type=float, help="center y in physical pixels")
    parser.add_argument("radius", type=float, help="radius in physical pixels")
    args = parser.parse_args()
    try:
        counts, failures, examples = check_reveal(
            read_image(args.old), read_image(args.new), read_image(args.frame),
            args.cx, args.cy, args.radius,
        )
    except ValueError as error:
        parser.error(str(error))
    print(f"Theme-distinct pixels: {counts}; unexpected pixels: {failures}")
    for side, x, y, pixel, expected in examples:
        print(f"{side} ({x},{y}) was {pixel}; expected {expected}")
    if not all(counts.values()):
        parser.error("use a partial reveal with distinguishable pixels on both sides")
    return int(any(failures.values()))


if __name__ == "__main__":
    raise SystemExit(main())
