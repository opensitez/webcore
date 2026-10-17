#!/usr/bin/env python3
"""Sample presented frames against a reviewed reference, without forcing render."""

import argparse
import json
import tempfile
import time
from pathlib import Path

from PIL import Image, ImageChops

from debugclient import DebugClient


def pixels(path, crop):
    with Image.open(path) as image:
        image = image.convert("RGBA")
        return image.crop(crop) if crop else image.copy()


def matches(client, destination, reference, crop):
    reply = client.raw({"cmd": "screenshot", "presented": True, "out": str(destination)})
    if not reply.get("ok"):
        raise RuntimeError(reply)
    actual = pixels(destination, crop)
    if actual.size != reference.size:
        return False
    difference = ImageChops.difference(actual, reference)
    return difference.convert("RGB").getbbox() is None and difference.getchannel("A").getextrema() == (0, 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("url")
    parser.add_argument("reference", type=Path)
    parser.add_argument("--port", type=int, default=9222)
    parser.add_argument("--crop", type=int, nargs=4, metavar=("LEFT", "TOP", "RIGHT", "BOTTOM"))
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--timeout", type=float, default=15.0)
    parser.add_argument("--interval", type=float, default=0.05)
    parser.add_argument("--stable-for", type=float, default=1.0)
    parser.add_argument("--start-url", default="about:blank")
    parser.add_argument("--click-selector", help="activate this link on start-url instead of direct navigation")
    args = parser.parse_args()
    if args.runs < 1 or args.timeout <= 0 or args.interval <= 0 or args.stable_for < 0:
        parser.error("runs, timeout and interval must be positive; stable-for must be nonnegative")
    if args.stable_for >= args.timeout:
        parser.error("stable-for must be shorter than timeout")
    if args.crop and (args.crop[2] <= args.crop[0] or args.crop[3] <= args.crop[1]):
        parser.error("crop must have positive width and height")
    if args.click_selector and args.start_url == "about:blank":
        parser.error("click-selector requires a start-url containing the link")
    reference = pixels(args.reference, args.crop)
    results = []
    with DebugClient(args.port) as client, tempfile.TemporaryDirectory(prefix="webcore-paint-probe-") as directory:
        destination = Path(directory) / "presented.png"
        for run in range(args.runs):
            # Clear the old identical frame before timing a same-URL navigation.
            reply = client.navigate(args.start_url)
            if not reply.get("ok"):
                raise RuntimeError(reply)
            deadline = time.perf_counter() + args.timeout
            while matches(client, destination, reference, args.crop):
                if time.perf_counter() >= deadline:
                    raise RuntimeError("previous matching frame was not cleared")
                time.sleep(args.interval)
            if args.click_selector:
                deadline = time.perf_counter() + args.timeout
                while True:
                    reply = client.raw({"cmd": "find", "selector": args.click_selector})
                    elements = reply.get("elements", [])
                    if elements and elements[0]["w"] > 0 and elements[0]["h"] > 0:
                        break
                    if time.perf_counter() >= deadline:
                        raise RuntimeError("start-page link never acquired geometry")
                    time.sleep(args.interval)
                reply = client.raw({"cmd": "scroll", "y": max(0, elements[0]["y"] - 100)})
                if not reply.get("ok"):
                    raise RuntimeError(reply)
            client.raw({"cmd": "profile", "reset": True})
            start = time.perf_counter()
            reply = (client.raw({"cmd": "click", "selector": args.click_selector})
                     if args.click_selector else client.navigate(args.url))
            if not reply.get("ok"):
                raise RuntimeError(reply)
            last_mismatch_ms = 0.0
            samples = 0
            matched_ms = None
            candidate_ms = None
            lost_matches = 0
            while time.perf_counter() - start < args.timeout:
                matched = matches(client, destination, reference, args.crop)
                sampled_ms = (time.perf_counter() - start) * 1000
                samples += 1
                if matched:
                    if candidate_ms is None:
                        candidate_ms = sampled_ms
                    if sampled_ms - candidate_ms >= args.stable_for * 1000:
                        matched_ms = candidate_ms
                        break
                else:
                    if candidate_ms is not None:
                        lost_matches += 1
                    candidate_ms = None
                    last_mismatch_ms = sampled_ms
                time.sleep(args.interval)
            result = {
                "run": run + 1,
                "reference_match_observed": matched_ms is not None,
                "first_reference_match_sample_ms": matched_ms,
                "last_mismatch_sample_ms": last_mismatch_ms,
                "samples": samples,
                "required_stable_seconds": args.stable_for,
                "lost_reference_matches": lost_matches,
                "activation": "link-click" if args.click_selector else "direct-navigation",
            }
            results.append(result)
            print(json.dumps(result), flush=True)
    observed = sorted(r["first_reference_match_sample_ms"] for r in results if r["reference_match_observed"])
    print(json.dumps({
        "runs": len(results), "matched_runs": len(observed),
        "median_reference_match_sample_ms": (
            (observed[(len(observed) - 1) // 2] + observed[len(observed) // 2]) / 2
            if len(observed) == len(results) else None
        ),
        "measurement": "sampled upper bound; debug/screenshot overhead included; resource reuse depends on prior browser visits",
    }))
    return 0 if len(observed) == len(results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
