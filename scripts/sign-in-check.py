"""Asks Apple whether a new Connect sign-in gets as far as the password.

It uses an address that doesn't exist, so Apple's normal answer is "entered incorrectly".
Apple gives that answer to every address when it doesn't like the app, so an empty address
has to get another one. Any other answer means Apple changed something.
Needs curl, openssl and websockets.
"""

import base64
import hashlib
import json
import os
import plistlib
import secrets
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

from websockets.sync.client import connect

SERVERS = [
    "https://ani.iloader.app",
    "https://ani.sidestore.io",
    "https://mac-ani.jkcoxson.com",
]
MAC = "<MacBookPro17,1> <Mac OS X;27.2.1;26B131> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"
AGENT = "akd/1.0 CFNetwork/3896.200.61 Darwin/27.2.0"
SERIAL = "EXIACONNECT1"
APP = {
    "X-Apple-Client-App-Name": "Exia Connect",
    "X-Apple-I-Client-Bundle-Id": "com.projectexia.connect",
}
REFUSED = {-29004, -22410}
WRONG_ACCOUNT = {-20970, -20101, -22406}
NO_ADDRESS = -80002
TRIES = 10
CA = Path(tempfile.gettempdir()) / "apple-root.pem"


def curl(url, body=None, headers={}):
    command = ["curl", "-sS", "--fail-with-body", "-m", "25", url]
    if "apple.com/grandslam" in url:
        command += ["--cacert", str(CA)]
    for name, value in headers.items():
        command += ["-H", f"{name}: {value}"]
    if body is not None:
        command += ["--data-binary", "@-"]
    run = subprocess.run(command, input=body, capture_output=True)
    if run.returncode:
        raise RuntimeError(f"{url}: {(run.stderr or run.stdout)[:200].decode(errors='replace')}")
    return run.stdout


def apple(url, request, headers={}):
    body = plistlib.dumps({"Header": {"Version": "1.0.1"}, "Request": request})
    reply = curl(
        url,
        body,
        {
            "Content-Type": "text/x-xml-plist",
            "Accept": "text/x-xml-plist",
            "X-Mme-Client-Info": MAC,
            "User-Agent": AGENT,
            "X-Xcode-Version": "27.0 (27A5218g)",
            "X-Apple-App-Info": "com.apple.gs.xcode.auth",
            "X-Apple-I-SRL-NO": SERIAL,
            **headers,
        },
    )
    return plistlib.loads(reply)["Response"]


def identity(server, urls):
    key = secrets.token_bytes(16)
    device = str(uuid.UUID(bytes=key)).upper()
    sent = {"X-Mme-Device-Id": device, "X-Apple-I-MD-LU": hashlib.sha256(key).hexdigest()}
    with connect(server.replace("https", "wss") + "/v3/provisioning_session") as socket:
        while True:
            message = json.loads(socket.recv(timeout=25))
            kind = message["result"]
            if kind == "GiveIdentifier":
                answer = {"identifier": base64.b64encode(key).decode()}
            elif kind == "GiveStartProvisioningData":
                answer = {"spim": apple(urls["midStartProvisioning"], {}, sent)["spim"]}
            elif kind == "GiveEndProvisioningData":
                reply = apple(urls["midFinishProvisioning"], {"cpim": message["cpim"]}, sent)
                answer = {"ptm": reply["ptm"], "tk": reply["tk"]}
            elif kind == "ProvisioningSuccess":
                break
            else:
                raise RuntimeError(f"{server}: {message}")
            socket.send(json.dumps(answer))
    body = {"identifier": base64.b64encode(key).decode(), "adi_pb": message["adi_pb"]}
    headers = json.loads(
        curl(
            server + "/v3/get_headers",
            json.dumps(body).encode(),
            {"Content-Type": "application/json"},
        )
    )
    return {
        "X-Mme-Device-Id": device,
        "X-Apple-I-MD": headers["X-Apple-I-MD"],
        "X-Apple-I-MD-M": headers["X-Apple-I-MD-M"],
    }


def sign_in(machine, address):
    request = {
        "A2k": os.urandom(256),
        "cpd": {
            "bootstrap": "true",
            "icscrec": "true",
            "loc": "en_US",
            "pbe": "false",
            "prkgen": "true",
            "svct": "iCloud",
            **machine,
        },
        "o": "init",
        "ps": ["s2k", "s2k_fo"],
        "u": address,
    }
    status = apple("https://gsa.apple.com/grandslam/GsService2", request, APP).get("Status", {})
    return status.get("ec"), status.get("em")


def check(server, urls):
    for attempt in range(1, TRIES + 1):
        machine = identity(server, urls)
        code, text = sign_in(machine, f"exia-check-{secrets.token_hex(8)}@icloud.com")
        if code in WRONG_ACCOUNT:
            empty, text = sign_in(machine, "")
            if empty != NO_ADDRESS:
                return f"{server}: Apple refuses every address, also right ones: {empty} {text}"
            print(f"{server}: works, attempt {attempt}")
            return None
        if code not in REFUSED:
            return f"{server}: Apple gave a new answer: {code} {text}"
    return f"{server}: Apple refused {TRIES} machine identities ({code})"


def steady(work, *arguments):
    for wait in (20, 60, 0):
        try:
            return work(*arguments)
        except Exception as error:
            if not wait:
                raise
            print(f"Trying again in {wait} s: {error or type(error).__name__}")
            time.sleep(wait)


def addresses():
    root = curl("https://www.apple.com/appleca/AppleIncRootCertificate.cer")
    convert = ["openssl", "x509", "-inform", "der", "-out", str(CA)]
    subprocess.run(convert, input=root, check=True)
    bag = curl(
        "https://gsa.apple.com/grandslam/GsService2/lookup",
        headers={"X-Mme-Client-Info": MAC, "User-Agent": AGENT},
    )
    return plistlib.loads(bag)["urls"]


def main():
    urls = steady(addresses)
    problems = []
    for server in SERVERS:
        try:
            problem = steady(check, server, urls)
        except Exception as error:
            problem = f"{server}: {error or type(error).__name__}"
        if problem:
            problems.append(problem)
    for problem in problems:
        print(f"::error title=Apple sign-in::{problem}")
    sys.exit(bool(problems))


if __name__ == "__main__":
    main()
