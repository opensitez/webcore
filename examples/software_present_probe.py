"""Measure idle software presentation at verified native viewport sizes."""

import argparse
import json
import math
import time
from pathlib import Path

from debugclient import DebugClient


def loaded_page_title(client, page):
    tabs = client.raw({"cmd": "tabs"})
    active = [tab for tab in tabs.get("tabs", []) if tab.get("active")]
    if not tabs.get("ok") or len(active) != 1:
        raise RuntimeError(f"cannot authenticate loaded tab: {tabs}")
    title = active[0].get("title", "")
    # <title> is not part of the rendered tree queried by client.text().
    if title == "Load error" or f"Could not load {page}" in client.text("h2"):
        raise RuntimeError(f"navigation failed: {page}: {client.text('body')}")
    return title


def verify_sample_viewport(window, capture, scale, physical_size):
    captured = [capture.get("width"), capture.get("height")]
    if (not window.get("ok") or window.get("scale") != scale
            or window.get("physical_size") != physical_size or captured != physical_size):
        raise RuntimeError(f"viewport changed during measurement: window={window}, capture={capture}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("port", type=int)
    parser.add_argument("output", type=Path)
    parser.add_argument("--seconds", type=float, default=5)
    parser.add_argument("--scales", type=float, nargs="+", default=[1, 2])
    parser.add_argument("--pages", nargs="+", default=[
        "about:blank", "http://localhost/websites/sapcommunity.html"])
    args = parser.parse_args()
    if not math.isfinite(args.seconds) or args.seconds <= 0:
        parser.error("--seconds must be finite and positive")
    args.output = args.output.resolve()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    results = []
    with DebugClient(args.port) as client:
        try:
            monitors = client.raw({"cmd": "native-window"}).get("monitors", [])
            for scale in args.scales:
                matching = [monitor for monitor in monitors if monitor["scale"] == scale]
                if not matching:
                    raise RuntimeError(f"no display at requested scale {scale}")
                client.raw({"cmd": "native-window", "monitor": matching[0]["index"], "fullscreen": False})
                deadline = time.monotonic() + 8
                while client.raw({"cmd": "native-window"}).get("scale") != scale:
                    if time.monotonic() > deadline:
                        raise RuntimeError(f"window did not move to scale {scale}")
                    time.sleep(.1)
                width, height = (1280, 900) if scale == 1 else (1600, 1000)
                client.raw({"cmd": "native-window", "fullscreen": False, "width": width, "height": height})
                deadline = time.monotonic() + 8
                while True:
                    window = client.raw({"cmd": "native-window"})
                    if window.get("scale") == scale and window.get("physical_size") == [width * scale, height * scale]:
                        break
                    if time.monotonic() > deadline:
                        raise RuntimeError(f"viewport mismatch: {window}")
                    time.sleep(.1)
                for page in args.pages:
                    client.navigate(page)
                    deadline = time.monotonic() + 30
                    while True:
                        state = client.raw({"cmd": "resource-states"})
                        if state.get("ok") and not any(state.get(key) for key in [
                            "loading", "layout_preparing", "pending_css", "pending_images"]):
                            break
                        if time.monotonic() > deadline:
                            raise RuntimeError(f"resources not settled: {state}")
                        time.sleep(.1)
                    title = loaded_page_title(client, page)
                    time.sleep(1)
                    window = client.raw({"cmd": "native-window"})
                    if window.get("scale") != scale or window.get("physical_size") != [width * scale, height * scale]:
                        raise RuntimeError(f"viewport changed before measurement: {window}")
                    client.raw({"cmd": "profile", "reset": True})
                    started = time.monotonic()
                    time.sleep(args.seconds)
                    profile = client.raw({"cmd": "profile", "limit": 400})
                    sample_seconds = time.monotonic() - started
                    capture = client.raw({"cmd": "screenshot", "presented": True,
                        "out": str(args.output.with_name(f"{args.output.stem}-{len(results)}.png"))})
                    if not capture.get("ok"):
                        raise RuntimeError(f"capture failed: {capture}")
                    window = client.raw({"cmd": "native-window"})
                    verify_sample_viewport(window, capture, scale, [width * scale, height * scale])
                    results.append({"page": page, "title": title, "window": window,
                        "seconds": sample_seconds, "resources": state,
                        "profile": profile, "capture": capture})
                    args.output.write_text(json.dumps(results, indent=2))
                    print(json.dumps({"page": page, "window": window, "phases": [
                        phase for phase in profile.get("phases", []) if phase["name"] in [
                            "browser_draw", "platform_present", "platform_image_create",
                            "platform_convert", "platform_buffer_acquire",
                            "browser_chrome_render", "browser_page_paint"]]}), flush=True)
        finally:
            client.raw({"cmd": "quit"})


if __name__ == "__main__":
    main()
