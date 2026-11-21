#!/usr/bin/env python3
"""Shared Kitty graphics inspection for unmigrated Python media tests.

Full image interaction assertions now live in Rust. This module remains
for the video fixtures until their scenarios are migrated.
"""
import base64
import importlib.util
import re
import struct
import time
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("ode_login_smoke", Path(__file__).with_name("smoke-matrix-support.py"))
login = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(login)


class Kitty:
    """Track terminal graphics state, including chunked PNGs and reused image IDs."""
    COMMAND = re.compile(rb"\x1b_G([^\x1b]*?)\x1b\\")

    def __init__(self):
        self.offset = 0
        self.upload = None
        self.images = {}
        self.placements = {}
        self.events = []

    def update(self, output):
        for match in self.COMMAND.finditer(output, self.offset):
            self.offset = match.end()
            header, _, payload = match.group(1).partition(b";")
            values = dict(part.split(b"=", 1) for part in header.split(b",") if b"=" in part)
            action = values.get(b"a")
            if action == b"t":
                self.upload = (values, bytearray())
            if action == b"t" or (action is None and self.upload is not None and payload):
                metadata, data = self.upload
                data.extend(base64.b64decode(payload))
                if values.get(b"m", b"0") == b"0":
                    image_id = int(metadata[b"i"])
                    if metadata.get(b"f") == b"100":
                        if data[:8] != b"\x89PNG\r\n\x1a\n":
                            raise AssertionError("native Kitty PNG transmission has no PNG header")
                        dimensions = struct.unpack("!II", data[16:24])
                    else:
                        dimensions = (int(metadata[b"s"]), int(metadata[b"v"]))
                    self.images[image_id] = dimensions
                    self.events.append(("upload", image_id, dimensions))
                    self.upload = None
            elif action == b"p":
                image_id = int(values[b"i"])
                placement_id = int(values.get(b"p", b"0"))
                if image_id not in self.images:
                    raise AssertionError("native Kitty placement references an unknown image")
                self.placements[(image_id, placement_id)] = dict(values)
                self.events.append(("place", image_id, self.images[image_id]))
            elif action == b"d":
                image_id = int(values[b"i"]) if b"i" in values else None
                placement_id = int(values[b"p"]) if b"p" in values else None
                for key in list(self.placements):
                    if (image_id is None or key[0] == image_id) and (placement_id is None or key[1] == placement_id):
                        del self.placements[key]
                if values.get(b"d") == b"I" and image_id is not None:
                    self.images.pop(image_id, None)
                self.events.append(("delete", image_id, placement_id))

    def active(self):
        return [self.images[key[0]] for key in self.placements]

    def geometry(self):
        fields = (b"x", b"y", b"w", b"h", b"c", b"r")
        return sorted((key, tuple(values.get(field) for field in fields))
                      for key, values in self.placements.items())


def wait(terminal, kitty, predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        terminal.read(0.05)
        kitty.update(terminal.output)
        if predicate():
            return
        if terminal.process.poll() is not None:
            break
    raise AssertionError(f"{description}; active={kitty.active()!r}, events={kitty.events[-12:]!r}\n{terminal.screen.text()}")
