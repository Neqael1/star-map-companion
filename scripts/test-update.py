#!/usr/bin/env python3
"""Check on this operating system that a released companion can update itself.

    python3 scripts/test-update.py [folder for build files]

Builds this version and a pretend newer one, serves the newer one from a local copy of GitHub's
release API, and drives a real update: check, download, install, restart. The builds use the
`test-update-server` feature, which released packages never have.
"""
import hashlib
import http.client
import http.server
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import zipfile

REPOSITORY = pathlib.Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
PROGRAM = "star-map-companion.exe" if WINDOWS else "star-map-companion"
PREVIOUS = "star-map-companion.previous.exe" if WINDOWS else "star-map-companion.previous"
NEWER = "99.0.0"


def check(passed, what):
    if not passed:
        raise SystemExit("FAILED: " + what)
    print("ok - " + what, flush=True)


def free_port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def build(source, target):
    # Speed matters more than a small file here.
    env = {**os.environ, "CARGO_TARGET_DIR": str(target), "CARGO_PROFILE_RELEASE_LTO": "off",
           "CARGO_PROFILE_RELEASE_OPT_LEVEL": "1", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "16"}
    subprocess.run(["cargo", "build", "--release", "--features", "test-update-server"], cwd=source, env=env, check=True)
    return target / "release" / PROGRAM


def newer_source(folder):
    shutil.copytree(REPOSITORY, folder, ignore=shutil.ignore_patterns("target", "dist", ".git", ".claude", "package", "unpacked"))
    for name in ("Cargo.toml", "Cargo.lock"):
        text = (folder / name).read_text(encoding="utf-8")
        text, count = re.subn(r'(name = "star-map-companion"\nversion = )"[^"]+"', rf'\1"{NEWER}"', text)
        assert count == 1, name
        (folder / name).write_text(text, encoding="utf-8", newline="\n")
    return folder


def package(program, folder):
    name = f"star-map-companion-{NEWER}-" + ("windows-x64" if WINDOWS else "linux-x86_64")
    path = folder / (name + (".zip" if WINDOWS else ".tar.gz"))
    if WINDOWS:
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            archive.write(program, f"{name}/{PROGRAM}")
    else:
        with tarfile.open(path, "w:gz") as archive:
            archive.add(program, f"{name}/{PROGRAM}")
    return path


def serve_release(path):
    content = path.read_bytes()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            base = f"http://127.0.0.1:{self.server.server_port}"
            body = content if self.path == "/file" else json.dumps({
                "tag_name": "v" + NEWER, "draft": False, "prerelease": False,
                "assets": [{"name": path.name, "size": len(content), "browser_download_url": base + "/file",
                            "digest": "sha256:" + hashlib.sha256(content).hexdigest()}],
            }).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}/latest"


def call(port, method, path, body=None):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=90)
    try:
        connection.request(method, path, body and json.dumps(body), {"Content-Type": "application/json"})
        response = connection.getresponse()
        return response.status, json.loads(response.read())
    finally:
        connection.close()


def until(condition, seconds=90):
    deadline = time.time() + seconds
    while time.time() < deadline:
        try:
            if result := condition():
                return result
        except (OSError, http.client.HTTPException, ValueError):
            pass  # Nothing answers while the companion starts or restarts.
        time.sleep(0.1)
    return None


def main():
    work = pathlib.Path(tempfile.mkdtemp(prefix="companion-update-"))
    target = pathlib.Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else work / "target"
    app = work / "Star Map Companion"
    app.mkdir()
    program = app / PROGRAM
    shutil.copy2(build(REPOSITORY, target), program)
    running = subprocess.run([program, "--version"], capture_output=True, text=True, check=True).stdout.split()[-1]
    newer = work / "newer"
    newer.mkdir()
    shutil.copy2(build(newer_source(work / "source"), target), newer / PROGRAM)

    port = free_port()
    env = {**os.environ, "APPDATA": str(work / "settings"), "XDG_CONFIG_HOME": str(work / "settings"), "HOME": str(work),
           "STAR_MAP_PORT": str(port), "STAR_MAP_GAME_LOG": str(work / "Game.log"),
           "STAR_MAP_UPDATE_URL": serve_release(package(newer / PROGRAM, work))}
    env.pop("STAR_MAP_NO_UPDATE", None)
    # Windows machines have a desktop, so use the tray there, as a player does.
    arguments = [str(program)] + ([] if WINDOWS else ["--no-tray"])
    output = open(work / "output.txt", "w")
    app_process = subprocess.Popen(arguments, env=env, stdout=output, stderr=output)
    update = lambda: call(port, "GET", "/api/update")[1]
    last = None
    try:
        check(until(lambda: update()["version"] == running), f"version {running} starts")
        plan = {"start": "everus", "missions": []}
        revision = call(port, "GET", "/api/shared-plan")[1]["revision"]
        check(call(port, "PUT", "/api/shared-plan", {"base": revision, "plan": plan})[0] == 200, "a plan is saved")
        call(port, "POST", "/api/update/check")
        last = until(lambda: (now := update())["state"] not in ("downloading", "current") and now)
        check(last and last["state"] == "installed" and last["latest"] == NEWER, f"version {NEWER} is installed")
        check(last["version"] == running, "the running version carries on until a restart")
        check(call(port, "POST", "/api/update/restart")[0] == 200, "a restart is accepted")
        check(until(lambda: update()["version"] == NEWER), "the new version answers on the same port")
        check(call(port, "GET", "/api/shared-plan")[1]["plan"] == plan, "the plan is kept")
        version_of = lambda name: subprocess.run([app / name, "--version"], capture_output=True, text=True).stdout.split()[-1]
        check(version_of(PROGRAM) == NEWER and version_of(PREVIOUS) == running, "the old version is kept as a backup")
        check(sorted(os.listdir(app)) == sorted([PROGRAM, PREVIOUS]), "nothing else is left in the folder")
    except BaseException:
        output.flush()
        print("last status:", last, "\nfolder:", sorted(os.listdir(app)))
        print((work / "output.txt").read_text(errors="replace"))
        raise
    finally:
        if WINDOWS:  # The restarted app is a process of its own.
            script = f"Get-Process star-map-companion -ErrorAction SilentlyContinue | Where-Object Path -eq '{program}' | Stop-Process -Force"
            subprocess.run(["powershell", "-NoProfile", "-Command", script])
        else:
            app_process.kill()
        app_process.wait(30)
        output.close()
    if not len(sys.argv) > 1:
        shutil.rmtree(work, ignore_errors=True)
    print("The update works.")


main()
