#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Captures how a real RGBCCT light describes each of its modes, over HTTP.

The light changes color, brightness and power during the capture (about 30 s).
Its initial color, white temperature, brightness and power are restored at the end. No persistent
option is changed.

Only the fields that describe the light are kept: no network name, address or
device name is written.

Usage:
    Set LIGHT_1_HTTP_IP, LIGHT_1_HTTP_USER and LIGHT_1_HTTP_PASSWORD, the same
    variables as tests/real_devices.rs, for example in a .env file at the root of
    the repository (ignored by git). The last two are optional. Then run:

    set -a; . ./.env; set +a; python3 tests/fixtures/light_mode/capture.py
"""

import json
import os
import pathlib
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

KEPT = ("POWER", "Dimmer", "Color", "HSBColor", "White", "CT", "Channel")
# Enough for a fade to complete.
SETTLE_SECONDS = 2.5

# Name of the case, then the commands that lead to it.
CASES = [
    ("color", ["Power ON", "HSBColor 120,100,50"]),
    ("color_off", ["Power OFF"]),
    ("color_dimmer_0", ["Power ON", "HSBColor 120,100,50", "Dimmer 0"]),
    ("white", ["Power ON", "CT 300", "Dimmer 50"]),
    ("white_off", ["Power OFF"]),
    ("white_dimmer_0", ["Power ON", "CT 300", "Dimmer 50", "Dimmer 0"]),
    ("color_and_white", ["Power ON", "Color FF00008080"]),
]


def send(command):
    """Sends a command and returns the JSON answer."""
    query = {"cmnd": command}
    if os.environ.get("LIGHT_1_HTTP_USER"):
        query["user"] = os.environ["LIGHT_1_HTTP_USER"]
        query["password"] = os.environ.get("LIGHT_1_HTTP_PASSWORD", "")
    url = f"http://{os.environ['LIGHT_1_HTTP_IP']}/cm?{urllib.parse.urlencode(query)}"
    with urllib.request.urlopen(url, timeout=10) as response:
        return json.load(response)


def light_fields(message):
    return {k: v for k, v in message.items() if k.startswith(KEPT)}


def read_state():
    """Returns the content of tele/<topic>/STATE, read with Status 11."""
    return light_fields(send("Status 11")["StatusSTS"])


def restore(initial):
    color_brightness = int(initial["HSBColor"].split(",")[2])
    if initial["White"] > 0 and color_brightness > 0:
        send(f"Color {initial['Color']}")
    elif initial["White"] > 0:
        send(f"CT {initial['CT']}")
        send(f"Dimmer {initial['Dimmer']}")
    else:
        # The light also remembers the white temperature it is not using.
        send(f"CT {initial['CT']}")
        send(f"HSBColor {initial['HSBColor']}")
    send(f"Power {initial.get('POWER', initial.get('POWER1', 'OFF'))}")


def main():
    if not os.environ.get("LIGHT_1_HTTP_IP"):
        sys.exit(__doc__)
    initial = read_state()
    if not {"HSBColor", "White", "CT"} <= initial.keys():
        sys.exit(f"Not an RGBCCT light: {initial}")

    folder = pathlib.Path(__file__).parent
    try:
        for name, commands in CASES:
            answers = {command: light_fields(send(command)) for command in commands}
            time.sleep(SETTLE_SECONDS)
            capture = {"answers": answers, "state": read_state()}
            text = json.dumps(capture, indent=2)
            (folder / f"{name}.json").write_text(text + "\n")
            print(f"{name}: {json.dumps(capture['state'])}")
    finally:
        restore(initial)
        print(f"restored: {json.dumps(read_state())}")


if __name__ == "__main__":
    try:
        main()
    except urllib.error.URLError as error:
        sys.exit(f"The light cannot be reached: {error.reason}")
