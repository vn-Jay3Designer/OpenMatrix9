# SPDX-License-Identifier: LGPL-2.1-or-later
"""Smoke-test the extracted standalone application and its system add-ons."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def smoke(app, addon_tool, system_addons, models=()):
    environment = {
        key: value for key, value in os.environ.items()
        if not key.upper().startswith(("OM9_", "DYLD_", "LD_"))
    }
    if os.name == "nt":
        system = Path(os.environ["SystemRoot"])
        environment["PATH"] = os.pathsep.join(map(str, [system / "System32", system]))
    else:
        environment["PATH"] = "/usr/bin:/bin"
    catalog = Path(__file__).resolve().parents[2] / "Resources/menu/layout.json"
    with tempfile.TemporaryDirectory(prefix="OM9 bundle smoke ") as temporary:
        workspace = Path(temporary)
        environment["OM9_CONFIG_DIR"] = str(workspace / "config")

        def run(*args, input=None, timeout=90):
            result = subprocess.run(
                [str(arg) for arg in args], cwd=workspace, env=environment,
                input=input, capture_output=True, timeout=timeout,
            )
            if result.returncode:
                raise RuntimeError(
                    f"{args}: exit {result.returncode} {result.stdout[-1800:]!r} {result.stderr[-1800:]!r}"
                )
            return result.stdout

        def mcp(commands, timeout=90):
            requests = [
                {"jsonrpc": "2.0", "id": i, "method": "tools/call",
                 "params": {"name": name, "arguments": args}}
                for i, (name, args) in enumerate(commands, start=1)
            ]
            replies = run(app, "--mcp", timeout=timeout, input=b"".join(
                json.dumps(request).encode() + b"\n" for request in requests
            ))
            replies = [json.loads(line) for line in replies.splitlines()]
            if len(replies) != len(commands):
                raise RuntimeError(f"Incomplete OM9 replay: {len(replies)} replies")
            for (name, _), reply in zip(commands, replies):
                if "error" in reply or reply["result"].get("isError"):
                    raise RuntimeError(f"OM9 replay failed at {name}: {reply!r}")
            return replies

        project = workspace / "box.om9"
        model = workspace / "box.3dm"
        reopened = workspace / "reopened.om9"
        commands = [
            ("om9_new", {"name": "All-in-one smoke"}),
            ("om9_command", {"text": "Box 4 5 6"}),
            ("om9_save", {"path": str(project)}),
            ("om9_open", {"path": str(project)}),
            ("om9_state", {}),
        ]
        replies = mcp(commands)
        state = json.loads(replies[-1]["result"]["content"][0]["text"])
        if not project.is_file() or state["objects_total"] != 1 or state["objects"][0]["kind"] != "Brep":
            raise RuntimeError(f"Expected a reopened Box BRep: {state!r}")

        stl = workspace / "box.stl"
        mcp([("om9_open", {"path": str(project)}), ("om9_select", {"all": True}), ("om9_export_stl", {"path": str(stl)})])
        if stl.stat().st_size != 84 + 50 * 12:
            raise RuntimeError(f"The box exported as {stl.stat().st_size} bytes of STL, not 12 triangles")

        run(app, "--export-3dm", project, model)
        run(app, "--import-3dm", model, reopened)
        if model.stat().st_size == 0 or reopened.stat().st_size == 0:
            raise RuntimeError("Empty 3DM round-trip")
        # Real files written by Rhino: File > Open, Save as .om9, open that again.
        for index, source in enumerate(models):
            before = source.read_bytes()
            saved = workspace / f"model{index}.om9"
            started = time.monotonic()
            replies = mcp([
                ("om9_open", {"path": str(source)}), ("om9_save", {"path": str(saved)}),
                ("om9_open", {"path": str(saved)}),
            ], timeout=300)
            counts = [json.loads(replies[i]["result"]["content"][0]["text"])["objects_total"] for i in (0, 2)]
            if counts[0] == 0 or counts[0] != counts[1] or source.read_bytes() != before:
                raise RuntimeError(f"{source.name}: objects opened/reopened {counts}")
            print(f"Opened {source.name}: {counts[0]} objects, saved and reopened, {time.monotonic() - started:.1f} s")
            stl = workspace / f"model{index}.stl"
            try:
                mcp([("om9_open", {"path": str(saved)}), ("om9_select", {"all": True}),
                     ("om9_export_stl", {"path": str(stl)})], timeout=300)
                print(f"  exported as STL: {(stl.stat().st_size - 84) // 50} triangles")
            except RuntimeError as error:
                # A sample may hold only curves or open surfaces, which an STL cannot take.
                print(f"  not exported as STL: {str(error)[-400:]}")
        for addon in ("om9_matrix", "ring_sizes"):
            run(addon_tool, "--system", system_addons, "--config",
                workspace / "addon-test", "--catalog", catalog, "enable", addon, "--yes")
        if sys.platform == "darwin":
            print(run(app, "--smoke-geometry-clipboard").decode().strip())
        print("All-in-one smoke passed: BRep save/open, native 3DM round-trip, Matrix and Ring Sizes")


def example_models():
    """Rhino's own sample files from the openNURBS checkout the build made, if it is here."""
    build = Path(__file__).resolve().parents[2] / "build"
    roots = [build / "standalone-deps/opennurbs", *build.glob("ci/*/dependencies/opennurbs")]
    # The example file is one the strict reader refuses (dimension_styles).
    names = ["V4/v4_example_file.3dm", "V4/v4_MechPartA.3dm", "V7/v7_rhino_logo_nurbs.3dm", "V8/v8_caps_and_joins.3dm"]
    for root in roots:
        found = [root / "example_files" / name for name in names]
        found = [path for path in found if path.is_file()]
        if found:
            return found
    print("No Rhino sample files here: opening real .3dm files was not checked")
    return []


if __name__ == "__main__":
    argument_parser = argparse.ArgumentParser(description=__doc__)
    argument_parser.add_argument("--app", type=Path, required=True)
    argument_parser.add_argument("--addon-tool", type=Path, required=True)
    argument_parser.add_argument("--system-addons", type=Path)
    argument_parser.add_argument("--model", type=Path, action="append", default=[], help="a .3dm, .obj or .stl to open")
    options = argument_parser.parse_args()
    app = options.app.resolve(strict=True)
    system_addons = options.system_addons or app.parent / "addons"
    smoke(app, options.addon_tool.resolve(strict=True), system_addons.resolve(strict=True),
          [model.resolve(strict=True) for model in options.model or example_models()])
