"""Fails when Connect contacts an Apple TV that nobody asked it about.

Every question holds the TV awake, so Connect may read a TV once and then has to leave it
alone. This starts the real app hidden with a pretend TV and counts what reaches that TV.
On a Mac the pretend TV sits behind Xcode's devicectl, on Windows it is on the network.
Usage: python scripts/apple-tv-test.py <Exia Connect.app or exia-connect.exe>
On Windows it needs zeroconf and saves a pretend pairing in Credential Manager, so run it
only on a computer without Connect.
"""

import base64
import json
import os
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

START = 40
QUIET = 150
READS = 2
SCANS = 6

DEVICECTL = r'''import datetime, json, os, sys, time
here = os.path.dirname(os.path.abspath(__file__))
args = sys.argv[2:]
with open(os.path.join(here, "calls"), "a") as f:
    f.write(f"{time.time():.1f} {' '.join(args)}\n")
if args[:2] == ["list", "devices"]:
    result = {"devices": [{
        "hardwareProperties": {"reality": "physical", "deviceType": "appleTV", "udid": "pretend-tv"},
        "deviceProperties": {"name": "Pretend TV", "osVersionNumber": "27.2"},
        "connectionProperties": {"pairingState": "paired", "tunnelState": "disconnected"},
    }]}
elif os.path.exists(os.path.join(here, "asleep")):
    sys.exit(1)
elif args[:3] == ["device", "info", "apps"]:
    result = {"apps": [{"bundleIdentifier": "com.projectexia.app.TEAM000000", "version": "1.9.1", "bundleVersion": "300"}]}
elif args[:3] == ["device", "profile", "list"]:
    ends = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(days=6)
    result = {"provisioningProfiles": [{"name": "Exia: com.projectexia.app.TEAM000000", "expirationDate": ends.strftime("%Y-%m-%dT%H:%M:%S.000Z")}]}
else:
    result = {}
print(json.dumps({"result": result}))
'''


class MacTV:
    def __init__(self, folder):
        self.tools = folder / "Developer/usr/bin"
        self.tools.mkdir(parents=True)
        (self.tools / "devicectl").touch()
        (self.tools / "devicectl.py").write_text(DEVICECTL)
        fake = self.tools / "xcrun"
        fake.write_text(
            f'#!/bin/sh\nunset DEVELOPER_DIR\nexec "{sys.executable}" "{self.tools}/devicectl.py" "$@"\n'
        )
        fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
        self.env = {"DEVELOPER_DIR": str(folder / "Developer")}

    def clear(self):
        (self.tools / "calls").write_text("")

    def sleep(self):
        (self.tools / "asleep").touch()

    def seen(self):
        lines = [line.split(" ", 1) for line in (self.tools / "calls").read_text().splitlines()]
        scans = sum(c.startswith("list devices") for _, c in lines)
        return scans, [(float(t), c) for t, c in lines if not c.startswith("list devices")]


class WindowsTV:
    NAME = "2BE6E510-0325-4365-923E-B14C6F57DB3A"
    TAG = "kXjlTr2l"
    IRK = "Mgp6ZGPzXM2ku9br46vsiw=="

    def __init__(self, folder):
        from zeroconf import ServiceInfo, Zeroconf

        self.env = {"LOCALAPPDATA": str(folder)}
        self.calls = []
        self.save("paired", "pretend".encode("utf-16-le"))
        self.save("pretend", json.dumps({
            "key": "pretend",
            "public": "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            "private": "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60",
            "identifier": "pretend-computer",
            "irk": base64.b64decode(self.IRK).hex(),
            "udid": "pretend-tv",
            "name": "Pretend TV",
            "os": "27.2",
        }).encode())
        self.server = socket.create_server(("0.0.0.0", 0))
        threading.Thread(target=self.listen, daemon=True).start()
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("8.8.8.8", 53))
            address = s.getsockname()[0]
        kind = "_remotepairing._tcp.local."
        self.bonjour = Zeroconf()
        self.bonjour.register_service(ServiceInfo(
            kind, f"pretend.{kind}", port=self.server.getsockname()[1], server="pretend-tv.local.",
            addresses=[socket.inet_aton(address)],
            properties={"identifier": self.NAME, "authTag": self.TAG},
        ))

    @staticmethod
    def save(user, secret):
        import ctypes
        from ctypes import wintypes

        class Credential(ctypes.Structure):
            _fields_ = [
                ("Flags", wintypes.DWORD), ("Type", wintypes.DWORD), ("TargetName", wintypes.LPWSTR),
                ("Comment", wintypes.LPWSTR), ("LastWritten", wintypes.FILETIME),
                ("Size", wintypes.DWORD), ("Blob", ctypes.c_char_p), ("Persist", wintypes.DWORD),
                ("AttributeCount", wintypes.DWORD), ("Attributes", ctypes.c_void_p),
                ("TargetAlias", wintypes.LPWSTR), ("UserName", wintypes.LPWSTR),
            ]

        c = Credential(Type=1, TargetName=f"{user}.com.projectexia.connect.tv", Size=len(secret),
                       Blob=secret, Persist=1, UserName=user)
        if not ctypes.WinDLL("advapi32", use_last_error=True).CredWriteW(ctypes.byref(c), 0):
            raise ctypes.WinError(ctypes.get_last_error())

    def listen(self):
        while True:
            peer, _ = self.server.accept()
            self.calls.append((time.time(), "opened a connection"))
            threading.Thread(target=self.hold, args=(peer,), daemon=True).start()

    @staticmethod
    def hold(peer):
        try:
            while peer.recv(4096):
                pass
        except OSError:
            pass
        peer.close()

    def clear(self):
        self.calls.clear()

    def seen(self):
        return None, list(self.calls)


def run(app, home, tv, name, allowed):
    home.mkdir(exist_ok=True)
    tv.clear()
    env = {**os.environ, **tv.env, "HOME": str(home), "USERPROFILE": str(home)}
    program = subprocess.Popen([str(app), "--hidden"], env=env)
    started = time.time()
    try:
        time.sleep(START + QUIET)
        alive = program.poll() is None
    finally:
        program.kill()
        program.wait()
    scans, asked = tv.seen()
    asked = [(at - started, what) for at, what in asked]
    late = [a for a in asked if a[0] > START]
    print(f"{name}: contacted the TV {len(asked)} times, {len(late)} of them after {START} s")
    if scans is not None:
        print(f"  looked for devices {scans} times")
    for at, what in asked[:12]:
        print(f"  {at:6.1f} s  {what}")
    problems = []
    if not alive:
        problems.append("Connect stopped by itself")
    if scans is not None and scans < SCANS:
        problems.append("Connect hardly looked for devices, so this proves nothing")
    if allowed and not asked:
        problems.append("Connect never read the TV, so this proves nothing")
    if len(asked) > allowed:
        problems.append(f"contacted the TV {len(asked)} times, {allowed} allowed")
    if late:
        problems.append("contacted the TV on its own while nobody used Connect")
    for p in problems:
        print(f"  FAILED: {p}")
    sys.stdout.flush()
    return not problems


def main():
    app = Path(sys.argv[1]).resolve()
    mac = sys.platform == "darwin"
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        folder = Path(folder).resolve()
        if mac:
            app = app / "Contents/MacOS/Exia Connect"
        else:
            installed = folder / "Programs/Exia Connect/Exia Connect.exe"
            installed.parent.mkdir(parents=True)
            app = shutil.copy(app, installed)
        tv = (MacTV if mac else WindowsTV)(folder)
        passed = [
            run(app, folder / "home", tv, "First start", READS),
            run(app, folder / "home", tv, "Started again", 0),
        ]
        if mac:
            tv.sleep()
            passed.append(run(app, folder / "other", tv, "TV that doesn't answer", READS))
    if not all(passed):
        sys.exit(1)
    print("Connect leaves a sleeping Apple TV alone.")


main()
