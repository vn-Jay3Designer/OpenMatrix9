# SPDX-License-Identifier: LGPL-2.1-or-later
"""Open the packaged om9.exe with its window and fail when it does not stay up.

The headless smoke (--mcp) never creates a window, so a crash in window creation
or in the first UI frames used to pass CI. This starts the real UI from the
extracted all-in-one (with its system add-ons), on the build machine's software
adapter, and requires the process to be alive after the wait.
"""
import argparse
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from smoke_all_in_one import example_models

def ask(registrations, tool, arguments):
    """One request to the running window, over the bridge --mcp-live uses."""
    bridge = json.loads(next(registrations.glob("*.json")).read_text(encoding="utf-8"))
    host, port = bridge["address"].rsplit(":", 1)
    with socket.create_connection((host, int(port)), timeout=120) as connection:
        request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}}
        connection.sendall(json.dumps({"token": bridge["token"], "request": request}).encode() + b"\n")
        reply = json.loads(connection.makefile("rb").readline())["result"]
    if reply.get("isError"):
        raise RuntimeError(f"{tool}: {reply}")
    return json.loads(reply["content"][0]["text"])


def autosave(app, home, environment, source):
    """Open a .3dm in the window, add a solid and leave it: auto save must write a copy that opens."""
    settings = Path(home) / "autosave settings"
    settings.mkdir()
    (settings / "options.json").write_text(json.dumps({"autosave": {"enabled": True, "minutes": 1}}), encoding="utf-8")
    environment = dict(environment, OM9_UI_LAYOUT=str(settings / "ui-layout.json"))
    registrations = Path(home) / "OpenMatrix9" / "mcp-live"
    for left in registrations.glob("*.json"):
        left.unlink()
    log = Path(home) / "autosave stderr.txt"
    copy, drawn, wrong = None, 0, "no copy after four minutes"
    with open(log, "wb") as stderr:
        process = subprocess.Popen([str(app), str(source)], cwd=app.parent, env=environment,
                                   stdout=subprocess.DEVNULL, stderr=stderr)
        try:
            deadline = time.monotonic() + 240
            while copy is None and process.poll() is None and time.monotonic() < deadline:
                time.sleep(1)
                if drawn == 0 and any(registrations.glob("*.json")) and ask(registrations, "om9_state", {})["objects_total"] > 0:
                    ask(registrations, "om9_command", {"text": "Sphere 5"})
                    drawn = ask(registrations, "om9_state", {})["objects_total"]
                copy = next((settings / "autosave").glob("*/*.om9"), None)
        except (OSError, RuntimeError, ValueError) as error:
            wrong = str(error)
        finally:
            code = process.poll()
            if code is None:
                process.kill()
                process.wait(timeout=30)
    if copy is None:
        print(f"auto save failed with {source.name}, {drawn} objects, exit {code}: {wrong}", file=sys.stderr)
        print(log.read_text(encoding="utf-8", errors="replace")[-6000:], file=sys.stderr)
        return False
    request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "om9_open", "arguments": {"path": str(copy)}}}
    reply = subprocess.run([str(app), "--mcp"], cwd=app.parent, env=environment, capture_output=True, timeout=300,
                           input=json.dumps(request).encode() + b"\n").stdout
    kept = json.loads(json.loads(reply)["result"]["content"][0]["text"])["objects_total"]
    print(json.dumps({"autosave": source.name, "objects drawn": drawn, "objects in the copy": kept}))
    return kept == drawn


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--app", required=True)
    parser.add_argument("--seconds", type=float, default=25.0)
    options = parser.parse_args()
    app = Path(options.app).resolve()
    with tempfile.TemporaryDirectory(prefix="om9-launch-") as home:
        environment = dict(os.environ)
        environment.update({
            "APPDATA": home,
            "LOCALAPPDATA": home,
            "OM9_SMOKE_SOFTWARE_GPU": "1",
            "OM9_STARTUP_DIALOG": "0",
            "RUST_BACKTRACE": "1",
        })
        drawing = Path(home) / "drawing.om9"
        subprocess.run([str(app), "--create-fixture", str(drawing)], cwd=app.parent, env=environment,
                       check=True, timeout=60, stdout=subprocess.DEVNULL)
        # A plain start, then the start a double click on a .om9 file makes.
        for arguments in ([], [str(drawing)]):
            log = Path(home) / "stderr.txt"
            with open(log, "wb") as stderr:
                process = subprocess.Popen([str(app), *arguments], cwd=app.parent, env=environment,
                                           stdout=subprocess.DEVNULL, stderr=stderr)
                deadline = time.monotonic() + options.seconds
                while time.monotonic() < deadline and process.poll() is None:
                    time.sleep(0.5)
                code = process.poll()
                if code is None:
                    process.kill()
                    process.wait(timeout=30)
            text = log.read_text(encoding="utf-8", errors="replace")
            receipt = Path(home) / "OpenMatrix9" / "startup-failure.json"
            receipt_text = receipt.read_text(encoding="utf-8", errors="replace") if receipt.exists() else ""
            if code is not None:
                print(f"om9.exe closed after start with exit {code}", file=sys.stderr)
                print(text[-6000:], file=sys.stderr)
                print(receipt_text, file=sys.stderr)
                return 1
            if "panicked" in text:
                print("om9.exe panicked while starting", file=sys.stderr)
                print(text[-6000:], file=sys.stderr)
                return 1
        print(json.dumps({"launch": "ok", "seconds": options.seconds}))
        models = example_models()
        if models and not autosave(app, home, environment, models[0]):
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
