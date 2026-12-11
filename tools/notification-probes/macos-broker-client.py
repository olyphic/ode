#!/usr/bin/env python3
"""Explicit synthetic VM control for the native broker; no account credentials.

Start the signed helper with --broker SOCKET, then run two clients with owner A/B.
Keep them alive while clicking their banners/history entries; each log must show
only its own Activated record. Message content is fixed synthetic text.
"""
import argparse
import datetime
import json
import pathlib
import select
import socket
import struct
import time
import uuid

parser = argparse.ArgumentParser()
parser.add_argument("--socket", required=True)
parser.add_argument("--owner", choices=["A", "B"], required=True)
parser.add_argument("--log", required=True)
parser.add_argument("--seconds", type=int, default=180)
args = parser.parse_args()
if not 1 <= args.seconds <= 600:
    parser.error("--seconds must be 1..600")

log_path = pathlib.Path(args.log)
log_path.parent.mkdir(parents=True, exist_ok=True)
instance = uuid.uuid4().hex
notification = uuid.uuid4().hex
start = time.monotonic()


def log(event, **fields):
    item = {"utc": datetime.datetime.now(datetime.timezone.utc).isoformat(), "elapsed": round(time.monotonic() - start, 3), "owner": args.owner, "event": event, **fields}
    line = json.dumps(item, sort_keys=True)
    print(line, flush=True)
    with log_path.open("a") as output:
        output.write(line + "\n")


def send(client, frame):
    data = json.dumps({"version": 2, **frame}, separators=(",", ":")).encode()
    if len(data) > 16384:
        raise RuntimeError("frame exceeds bound")
    client.sendall(struct.pack("!I", len(data)) + data)


client = socket.socket(socket.AF_UNIX)
deadline = time.monotonic() + 10
while True:
    try:
        client.connect(args.socket)
        break
    except (FileNotFoundError, ConnectionRefusedError):
        if time.monotonic() >= deadline:
            raise
        time.sleep(0.05)
send(client, {"op": "hello", "instance": instance})
log("connected", instance=instance, notification=notification)
buffer = bytearray()
shown = False
try:
    while time.monotonic() - start < args.seconds:
        ready, _, _ = select.select([client], [], [], 0.25)
        if not ready:
            continue
        data = client.recv(32768)
        if not data:
            log("disconnected")
            break
        buffer.extend(data)
        if len(buffer) > 65536:
            raise RuntimeError("input buffer exceeds bound")
        while len(buffer) >= 4:
            length = struct.unpack("!I", buffer[:4])[0]
            if not 0 < length <= 16384:
                raise RuntimeError("invalid frame prefix")
            if len(buffer) < length + 4:
                break
            frame = json.loads(buffer[4:4 + length])
            del buffer[:4 + length]
            log("response", response=frame)
            if frame.get("op") == "ready" and not shown:
                send(client, {"op": "show", "id": notification, "summary": f"Ode activation owner {args.owner}", "body": f"Synthetic notification for owner {args.owner}; click to test owner routing.", "expires_at": int(time.time()) + 600})
                shown = True
                log("show_sent")
            if frame.get("op") in ("activated", "closed", "delivered", "failed") and frame.get("id") != notification:
                raise RuntimeError("response belongs to another notification owner")
finally:
    try:
        send(client, {"op": "disconnect"})
    except OSError:
        pass
    client.close()
    log("ended")
