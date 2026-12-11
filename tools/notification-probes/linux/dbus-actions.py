#!/usr/bin/env python3
"""Synthetic GNOME/KDE action probe; never navigates or changes foreground focus."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import tempfile
import time

import dbus
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

SERVICE = "org.freedesktop.Notifications"
INTERFACE = SERVICE
OBJECT = "/org/freedesktop/Notifications"
MAX_EVENTS = 256
MAX_EARLY_SIGNALS = 64


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("actions", "observe"), default="actions")
    parser.add_argument("--notification-id", type=int)
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--delay-seconds", type=int, default=2)
    parser.add_argument("--output-directory", type=Path)
    args = parser.parse_args()
    if not 1 <= args.seconds <= 240 or not 0 <= args.delay_seconds <= 30:
        parser.error("seconds must be 1..240 and delay-seconds must be 0..30")
    if args.mode == "observe" and not (args.notification_id and 0 < args.notification_id <= 0xFFFFFFFF):
        parser.error("observe mode requires --notification-id 1..4294967295")
    if args.mode == "actions" and args.notification_id is not None:
        parser.error("actions mode obtains its own native ID")

    if args.output_directory:
        directory = args.output_directory.absolute()
        directory.mkdir(mode=0o700, parents=False, exist_ok=False)
    else:
        directory = Path(tempfile.mkdtemp(prefix="ode-notification-dbus-probe-"))
    os.chmod(directory, 0o700)
    output = (directory / "events.jsonl").open("x", encoding="utf-8", buffering=1)
    event_count = 0

    def record(event, **fields):
        nonlocal event_count
        if event_count >= MAX_EVENTS:
            return
        row = dict(event=event, guest_unix_ms=int(time.time() * 1000), **fields)
        text = json.dumps(row, ensure_ascii=True, separators=(",", ":"))
        if len(text.encode("utf-8")) > 16384:
            text = json.dumps(dict(event="oversized_event_rejected", guest_unix_ms=int(time.time() * 1000)))
        output.write(text + "\n")
        output.flush()
        print(text, flush=True)
        event_count += 1

    print("Probe directory: " + str(directory), flush=True)
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus(private=True)
    owner = str(bus.get_name_owner(SERVICE))
    proxy = dbus.Interface(bus.get_object(owner, OBJECT, introspect=False), INTERFACE)
    capabilities = sorted(str(item) for item in proxy.GetCapabilities(timeout=5))
    native_id = args.notification_id
    owned_id = None
    early = []
    stop_reason = "deadline"
    activated = False
    early_overflow = False
    loop = GLib.MainLoop()
    matches = []

    def stop(reason):
        nonlocal stop_reason
        stop_reason = reason
        loop.quit()
        return False

    def deliver(member, values, before_reply=False):
        nonlocal activated
        received_id = int(values[0])
        if native_id is None or received_id != native_id:
            return
        if member == "ActivationToken":
            raw = str(values[1]).encode("utf-8")
            record("activation_token", native_id=received_id, bytes=len(raw),
                   token_sha256=hashlib.sha256(raw).hexdigest(), before_notify_reply=before_reply)
        elif member == "ActionInvoked":
            is_default = str(values[1]) == "default"
            activated = activated or is_default
            record("action_invoked", native_id=received_id,
                   action="default" if is_default else "unknown", before_notify_reply=before_reply,
                   native_default_received=is_default, navigation_dispatched=False,
                   foreground_requested=False, duplicate_default=(is_default and getattr(deliver, "seen", False)))
            if is_default:
                deliver.seen = True
        elif member == "NotificationClosed":
            record("notification_closed", native_id=received_id, reason=int(values[1]),
                   before_notify_reply=before_reply)

    def received(*values, **headers):
        nonlocal early_overflow
        if (str(headers.get("sender")) != owner or str(headers.get("path")) != OBJECT
                or str(headers.get("interface")) != INTERFACE):
            return
        member = str(headers.get("member"))
        if member not in ("ActivationToken", "ActionInvoked", "NotificationClosed") or len(values) != 2:
            return
        if native_id is None:
            if len(early) >= MAX_EARLY_SIGNALS:
                early_overflow = True
                record("early_signal_limit_reached")
                stop("early-signal-overflow")
            else:
                early.append((member, values))
            return
        deliver(member, values)
        if event_count >= MAX_EVENTS - 2:
            stop("event-limit")

    def owner_changed(name, old, new):
        if str(name) == SERVICE and str(old) == owner and str(new) != owner:
            record("daemon_owner_changed")
            stop("daemon-owner-changed")

    matches.append(bus.add_signal_receiver(received, dbus_interface=INTERFACE,
        bus_name=owner, path=OBJECT, sender_keyword="sender", path_keyword="path",
        interface_keyword="interface", member_keyword="member"))
    matches.append(bus.add_signal_receiver(owner_changed, signal_name="NameOwnerChanged",
        dbus_interface="org.freedesktop.DBus", bus_name="org.freedesktop.DBus",
        path="/org/freedesktop/DBus", arg0=SERVICE))

    def notified(value):
        nonlocal native_id, owned_id
        native_id = owned_id = int(value)
        record("submitted", native_id=native_id, daemon_owner=owner, early_signal_count=len(early))
        if not early_overflow:
            for member, values in early:
                deliver(member, values, before_reply=True)
        early.clear()

    def failed(error):
        record("notify_failed", error_class=type(error).__name__)
        stop("notify-failed")

    def submit():
        if "actions" not in capabilities:
            record("actions_unsupported")
            return stop("actions-unsupported")
        proxy.Notify("ode", dbus.UInt32(0), "ode", "Ode Linux D-Bus action probe",
            "Synthetic test only. Click to record a native action; this does not navigate Ode.",
            dbus.Array(["default", "Open probe"], signature="s"),
            dbus.Dictionary({"urgency": dbus.Byte(1), "suppress-sound": dbus.Boolean(True)}, signature="sv"),
            dbus.Int32(-1), reply_handler=notified, error_handler=failed, timeout=10)
        return False

    record("ready", mode=args.mode, production_feature=False, synthetic=True,
           capabilities=capabilities, subscriptions_installed_before_notify=True,
           observer_limitation=("Directed signals to another sender may not be visible; absence is inconclusive."
                               if args.mode == "observe" else None),
           notification_id=native_id)
    if args.mode == "actions":
        GLib.timeout_add(max(1, args.delay_seconds * 1000), submit)
    GLib.timeout_add_seconds(args.seconds + args.delay_seconds, lambda: stop("deadline"))
    for signum in (signal.SIGINT, signal.SIGTERM):
        GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, signum, lambda: stop("signal"))

    try:
        loop.run()
    finally:
        if owned_id is not None:
            try:
                if str(bus.get_name_owner(SERVICE)) == owner:
                    proxy.CloseNotification(dbus.UInt32(owned_id), timeout=3)
                    record("close_requested", native_id=owned_id, method_acknowledged=True)
                else:
                    record("close_skipped_owner_changed", native_id=owned_id)
            except dbus.DBusException as error:
                record("close_failed", error_class=type(error).__name__)
        for match in matches:
            match.remove()
        bus.close()
        record("finished", reason=stop_reason, native_default_received=activated,
               navigation_dispatched=False, foreground_requested=False,
               early_signal_overflow=early_overflow)
        output.close()


if __name__ == "__main__":
    main()
