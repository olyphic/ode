#!/usr/bin/env python3
"""Drive ode --demo in a Unix PTY, check widgets, and verify terminal restoration.

Usage: python3 scripts/smoke-opentui.py [target/debug/ode] [--capture /tmp/ode-demo.txt]
No Matrix account or third-party Python packages are needed.
"""

import argparse
import base64
import codecs
import fcntl
import os
from pathlib import Path
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unicodedata
import zlib

ENTER_ALT = b"\x1b[?1049h"
LEAVE_ALT = b"\x1b[?1049l"


def width(text):
    return sum(0 if unicodedata.combining(c) else 2 if unicodedata.east_asian_width(c) in "WF" else 1 for c in text)


class Screen:
    """The small VT screen subset used by OpenTUI's text renderer, without styling."""

    def __init__(self, columns, rows):
        self.resize(columns, rows)
        self.buffer = ""
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.saved = (0, 0)
        self.last = " "

    def resize(self, columns, rows):
        self.columns, self.rows = columns, rows
        self.cells = [[" "] * columns for _ in range(rows)]
        self.x = self.y = 0

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.cells)

    def locate(self, value):
        for y, row in enumerate(self.cells):
            text = "".join(row)
            index = text.find(value)
            if index >= 0:
                return width(text[:index]), y
        raise AssertionError(f"control {value!r} was not visible\n{self.text()}")

    def put(self, character):
        if unicodedata.combining(character):
            if self.x:
                self.cells[self.y][min(self.x - 1, self.columns - 1)] += character
            return
        if self.x >= self.columns:
            self.x = 0
            self.linefeed()
        count = width(character)
        self.cells[self.y][self.x] = character
        if count == 2 and self.x + 1 < self.columns:
            self.cells[self.y][self.x + 1] = ""
        self.x += count
        self.last = character

    def linefeed(self):
        self.y += 1
        if self.y >= self.rows:
            self.cells.pop(0)
            self.cells.append([" "] * self.columns)
            self.y = self.rows - 1

    def csi(self, parameters, final):
        raw = parameters.lstrip("?>!")
        parts = raw.split(";")
        values = [int(p) if p.isdigit() else 0 for p in parts]
        n = values[0] or 1
        if final in "Hf":
            self.y = min((values[0] or 1) - 1, self.rows - 1)
            self.x = min(((values[1] if len(values) > 1 else 1) or 1) - 1, self.columns - 1)
        elif final == "A": self.y = max(0, self.y - n)
        elif final == "B": self.y = min(self.rows - 1, self.y + n)
        elif final == "C": self.x = min(self.columns - 1, self.x + n)
        elif final == "D": self.x = max(0, self.x - n)
        elif final == "E": self.y, self.x = min(self.rows - 1, self.y + n), 0
        elif final == "F": self.y, self.x = max(0, self.y - n), 0
        elif final == "G": self.x = min(self.columns - 1, n - 1)
        elif final == "d": self.y = min(self.rows - 1, n - 1)
        elif final == "J":
            mode = values[0]
            if mode in (2, 3): self.cells = [[" "] * self.columns for _ in range(self.rows)]
            elif mode == 0:
                self.cells[self.y][self.x:] = [" "] * (self.columns - self.x)
                for y in range(self.y + 1, self.rows): self.cells[y] = [" "] * self.columns
        elif final == "K":
            start, end = (0, self.columns) if values[0] == 2 else (0, self.x + 1) if values[0] == 1 else (self.x, self.columns)
            self.cells[self.y][start:end] = [" "] * (end - start)
        elif final == "X":
            end = min(self.columns, self.x + n)
            self.cells[self.y][self.x:end] = [" "] * (end - self.x)
        elif final == "b":
            for _ in range(n): self.put(self.last)
        elif final == "s": self.saved = self.x, self.y
        elif final == "u": self.x, self.y = self.saved

    def feed(self, data):
        self.buffer += self.decoder.decode(data)
        while self.buffer:
            if self.buffer.startswith("\x1b["):
                match = re.match(r"\x1b\[([\x30-\x3f]*[\x20-\x2f]*)([\x40-\x7e])", self.buffer)
                if not match: return
                self.csi(*match.groups())
                self.buffer = self.buffer[match.end():]
            elif self.buffer.startswith(("\x1b]", "\x1bP", "\x1b_")):
                match = re.search(r"\x07|\x1b\\", self.buffer[2:])
                if not match: return
                self.buffer = self.buffer[2 + match.end():]
            elif self.buffer.startswith("\x1b"):
                if len(self.buffer) < 2: return
                if self.buffer[1] == "7": self.saved = self.x, self.y
                elif self.buffer[1] == "8": self.x, self.y = self.saved
                skip = 3 if self.buffer[1] in "()" else 2
                if len(self.buffer) < skip: return
                self.buffer = self.buffer[skip:]
            else:
                character, self.buffer = self.buffer[0], self.buffer[1:]
                if character == "\r": self.x = 0
                elif character == "\n": self.linefeed()
                elif character == "\b": self.x = max(0, self.x - 1)
                elif character == "\t": self.x = min(self.columns - 1, ((self.x // 8) + 1) * 8)
                elif character >= " " and character != "\x7f": self.put(character)


class DemoPty:
    def __init__(self, executable, columns=120, rows=36, arguments=None, extra_env=None):
        self.master, self.slave = os.openpty()
        self.screen = Screen(columns, rows)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
        self.before = termios.tcgetattr(self.slave)
        # Separate open descriptions allow the host to set stdout nonblocking while input stays blocking.
        self.input = os.open(os.ttyname(self.slave), os.O_RDWR | os.O_NOCTTY)
        env = dict(os.environ, TERM="xterm-256color", COLORTERM="truecolor")
        env.update(extra_env or {})
        self.process = subprocess.Popen([str(executable), *(arguments if arguments is not None else ["--demo"])], stdin=self.input,
                                        stdout=self.slave, stderr=self.slave, env=env,
                                        start_new_session=True)
        self.output = bytearray()

    def send(self, data):
        os.write(self.master, data)

    def read(self, duration=0.15):
        deadline = time.monotonic() + duration
        while time.monotonic() < deadline:
            ready, _, _ = select.select([self.master], [], [], min(0.02, max(0, deadline - time.monotonic())))
            if ready:
                try: data = os.read(self.master, 65536)
                except OSError: break
                if not data: break
                self.output.extend(data)
                self.screen.feed(data)

    def wait_text(self, value, timeout=8):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.read(0.05)
            if value in self.screen.text(): return
            if self.process.poll() is not None: break
        raise AssertionError(f"timed out waiting for {value!r}\n{self.screen.text()}")

    def click(self, value):
        x, y = self.screen.locate(value)
        # SGR mouse coordinates are one-based. A full press/release activates native buttons.
        self.send(f"\x1b[<0;{x + 1};{y + 1}M\x1b[<0;{x + 1};{y + 1}m".encode())
        self.read()

    def paste(self, value):
        self.send(b"\x1b[200~" + value.encode() + b"\x1b[201~")
        self.read()

    def resize(self, columns, rows):
        self.screen.resize(columns, rows)
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))
        os.kill(self.process.pid, signal.SIGWINCH)
        self.read(0.3)

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()
        for fd in (self.master, self.slave, self.input): os.close(fd)


def sidebar_text(terminal):
    # The sidebar has a full outline; exclude its left edge and the adjacent chat.
    return "\n".join("".join(row).split("│", 2)[1]
                     for row in terminal.screen.cells if row and row[0] == "│")


def wait_space_disclosure(terminal, name, expanded):
    # Space avatars/initials occupy their own column between the disclosure and name.
    marker = "−" if expanded else "+"
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        if any(name in line and line.lstrip().startswith(marker)
               for line in sidebar_text(terminal).splitlines()):
            return
        terminal.read(0.05)
    raise AssertionError(f"Space {name!r} did not show {marker!r}:\n{terminal.screen.text()}")


def attachment_png(path):
    """Write a small real PNG using only the standard library."""
    def chunk(kind, data):
        return struct.pack("!I", len(data)) + kind + data + struct.pack("!I", zlib.crc32(kind + data))

    pixels = b"".join(b"\0" + bytes((40, 150, 220, 255)) * 32 for _ in range(24))
    path.write_bytes(b"\x89PNG\r\n\x1a\n"
                     + chunk(b"IHDR", struct.pack("!IIBBBBB", 32, 24, 8, 6, 0, 0, 0))
                     + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def attachment_smoke(terminal):
    """Review a real local image without opening a native picker or uploading it."""
    draft = "Attachment confirmation draft"
    terminal.paste(draft)
    with tempfile.TemporaryDirectory(prefix="ode-attachment-") as directory:
        path = Path(directory) / "attachment-preview-smoke.png"
        attachment_png(path)
        terminal.send(b"\x0f")  # Ctrl+O opens with its path field focused.
        terminal.wait_text("Attach a file")
        terminal.wait_text("Browse…")
        terminal.paste(str(path))
        terminal.wait_text("image/png")
        terminal.wait_text("32 × 24")
        terminal.wait_text(f"{path.stat().st_size} B")
        terminal.wait_text(path.name)
        terminal.read(0.2)
        if "Attach a file" not in terminal.screen.text():
            raise AssertionError("pasting a local image confirmed the attachment without an action")
        if "This action needs a Matrix account" in terminal.screen.text():
            raise AssertionError("preview inspection attempted a demo attachment upload")
        terminal.send(b"\x1b")
        terminal.wait_text(draft)
        if "Attach a file" in terminal.screen.text():
            raise AssertionError("Escape did not close the attachment preview")
        print("PASS: pasted local PNG shows filename, size, MIME, and dimensions until explicit confirmation; Escape preserves the draft")

        terminal.send(b"\x0f")
        terminal.wait_text("Attach a file")
        terminal.paste(str(path))
        terminal.send(b"\r")  # Confirmation may arrive before asynchronous inspection finishes.
        terminal.wait_text("This action needs a Matrix account")
        terminal.wait_text(draft)
        if "Attach a file" in terminal.screen.text():
            raise AssertionError("explicit attachment confirmation left the review dialog open")
        print("PASS: Enter confirms a validated attachment in the offline demo without sending its composer draft")
    terminal.send(b"\x0c\x15")  # Restore the empty composer expected by the remaining checks.
    terminal.read(0.1)


def composer_bounds(terminal):
    for top in range(terminal.screen.rows - 1, -1, -1):
        row = terminal.screen.cells[top]
        text = "".join(row)
        if "╭" not in text or "Message" not in text or "╮" not in text:
            continue
        left, right = text.index("╭"), text.rindex("╮")
        for bottom in range(top + 1, terminal.screen.rows):
            if terminal.screen.cells[bottom][left] == "╰" and terminal.screen.cells[bottom][right] == "╯":
                return left, right, top, bottom
    raise AssertionError("native composer outline was not visible\n" + terminal.screen.text())


def composer_contents(terminal):
    left, right, top, bottom = composer_bounds(terminal)
    return "\n".join("".join(row[left + 1:right]) for row in terminal.screen.cells[top + 1:bottom])


def emoji_choices(terminal):
    _, _, top, _ = composer_bounds(terminal)
    result = []
    for y in range(max(0, top - 8), top):
        row = "".join(terminal.screen.cells[y])
        for match in re.finditer(r"(\S+)\s+:([A-Za-z0-9_+\-]+):", row):
            result.append({"emoji": match[1], "alias": match[2],
                           "x": width(row[:match.start(2) - 1]), "y": y})
    return result


def wait_composer(terminal, value, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        terminal.read(0.05)
        if value in composer_contents(terminal):
            return
        if terminal.process.poll() is not None:
            break
    raise AssertionError(f"composer did not retain {value!r}\n{terminal.screen.text()}")


def clear_composer(terminal):
    terminal.send(b"\x0a\x1b[F\x15")  # Ctrl+J compose, End, native Ctrl+U clear-to-start.
    terminal.read(0.1)


def emoji_smoke(terminal):
    # These cases never submit a demo message; scope assertions to the composer so an accidental
    # send cannot pass merely because the same draft appears in the conversation afterward.
    clear_composer(terminal)
    terminal.send(b"Emoji Tab :tada")
    terminal.wait_text(":tada:")
    terminal.send(b"\t")
    wait_composer(terminal, "Emoji Tab 🎉")
    clear_composer(terminal)
    terminal.send(b"Emoji Enter :tada")
    terminal.wait_text(":tada:")
    terminal.send(b"\r")
    wait_composer(terminal, "Emoji Enter 🎉")
    print("PASS: raw shortcode typing opens completion and Tab/Enter insert emoji without sending the draft")

    clear_composer(terminal)
    terminal.send(b"Emoji arrows :grin")
    deadline = time.monotonic() + 8
    choices = []
    while time.monotonic() < deadline:
        terminal.read(0.05)
        choices = emoji_choices(terminal)
        if len(choices) >= 2:
            break
    if len(choices) < 2 or len(choices) > 6:
        raise AssertionError("emoji completion did not display two to six named shortcode choices\n" + terminal.screen.text())
    chosen = next((index for index, choice in enumerate(choices) if index and choice["emoji"] != choices[0]["emoji"]), None)
    if chosen is None:
        raise AssertionError("nonfirst emoji fixture had no distinct second choice")
    terminal.send(b"\x1b[B" * chosen + b"\t")
    wait_composer(terminal, "Emoji arrows " + choices[chosen]["emoji"])
    clear_composer(terminal)
    terminal.send(b"Emoji click :tada")
    terminal.wait_text(":tada:")
    choice = next((choice for choice in emoji_choices(terminal) if choice["alias"] == "tada"), None)
    if choice is None:
        raise AssertionError("tada choice was not inside the visible completion popup")
    terminal.send(f"\x1b[<0;{choice['x'] + 1};{choice['y'] + 1}M\x1b[<0;{choice['x'] + 1};{choice['y'] + 1}m".encode())
    wait_composer(terminal, "Emoji click 🎉")
    print("PASS: arrows choose a nonfirst emoji and pointer completion inserts the visible choice")

    clear_composer(terminal)
    terminal.send(b"Emoji Escape :tada")
    terminal.wait_text(":tada:")
    terminal.send(b"\x1b")
    terminal.read(0.2)
    wait_composer(terminal, "Emoji Escape :tada")
    if emoji_choices(terminal):
        raise AssertionError("Escape did not dismiss emoji suggestions")
    clear_composer(terminal)
    terminal.send(b"Emoji typed :thumbsup:")
    wait_composer(terminal, "Emoji typed 👍")
    if ":thumbsup:" in composer_contents(terminal):
        raise AssertionError("typed closing colon did not replace the exact shortcode")
    print("PASS: Escape retains literal draft text and a fully typed known shortcode converts in prose")

    for literal in ("`:tada:`", "https://example.org/:tada:", "12:30", r"\:tada:"):
        clear_composer(terminal)
        terminal.send(literal.encode())
        wait_composer(terminal, literal)
        if emoji_choices(terminal):
            raise AssertionError("code, URL, time, or escaped literal unexpectedly opened emoji completion")
    clear_composer(terminal)
    literal = "Pasted message :tada: stays literal"
    terminal.paste(literal)
    wait_composer(terminal, literal)
    if emoji_choices(terminal):
        raise AssertionError("pasting a full message triggered unrelated emoji completion")
    print("PASS: code, URLs, times, escaped colons, and pasted full messages retain literal text")

    clear_composer(terminal)
    terminal.send(b"Emoji pasted ")
    terminal.paste(":thumbsup:")
    wait_composer(terminal, "Emoji pasted :thumbsup:")
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline:
        terminal.read(0.05)
        if any(choice["alias"] == "thumbsup" for choice in emoji_choices(terminal)):
            break
    else:
        raise AssertionError("pasted closed shortcode did not offer an explicit completion choice")
    terminal.send(b"\r")
    wait_composer(terminal, "Emoji pasted 👍")
    print("PASS: pasted exact shortcode remains literal until explicit completion Enter inserts without sending")

    clear_composer(terminal)
    terminal.send(b"Hello @ma")
    terminal.wait_text("@maya:example.org")
    terminal.send(b"\t")
    wait_composer(terminal, "Hello @maya:example.org")
    for row in terminal.screen.cells[:composer_bounds(terminal)[2]]:
        if "Emoji Tab 🎉" in "".join(row) or "Emoji Enter 🎉" in "".join(row):
            raise AssertionError("emoji completion accidentally submitted a demo message")
    clear_composer(terminal)
    print("PASS: @mention completion remains available after emoji completion without submitting any message")


def smoke(executable, capture=None):
    # Force terminal clipboard output so copy checks never overwrite the host clipboard.
    terminal = DemoPty(executable, extra_env={"SSH_CONNECTION": "192.0.2.1 54231 192.0.2.2 22"})
    try:
        terminal.wait_text("OFFLINE DEMO")
        terminal.wait_text("Nothing leaves your machine.")
        terminal.send(b"\x1b[1;4B")  # Alt+Shift+Down: next unread, including direct messages.
        terminal.wait_text("Hey! This is a direct conversation.")
        terminal.send(b"\x1b[1;4B")
        terminal.wait_text("Welcome in.")
        terminal.send(b"\x1b[1;4A")  # Previous unread, in canonical sidebar order.
        terminal.wait_text("Hey! This is a direct conversation.")
        print("PASS: Alt+Shift+Up/Down switch between unread rooms")
        terminal.click("Design & ideas")
        terminal.wait_text("Welcome in.")
        terminal.send(b"\x0c")
        terminal.paste("Sidebar disclosure draft")
        for collapsed in (True, False, True, False):
            terminal.click("Workspace")
            wait_space_disclosure(terminal, "Workspace", not collapsed)
            terminal.read(0.15)
            terminal.wait_text("Welcome in.")
            terminal.wait_text("Sidebar disclosure draft")
            sidebar = sidebar_text(terminal)
            if ("Design & ideas" in sidebar) == collapsed:
                raise AssertionError("Space disclosure did not update its child rows")
            if "▶" in sidebar:
                raise AssertionError("Space disclosure enabled an unexpected selection triangle")
        print("PASS: repeated Space disclosure preserves its open conversation and draft without a selection triangle")
        # Exercise the legacy terminal bytes as well as native TestApp shortcut events.
        terminal.send(b"\x00")  # Ctrl+Space: the selected Workspace folder gains focus.
        terminal.send(b"h")
        wait_space_disclosure(terminal, "Workspace", False)
        terminal.send(b"l")
        wait_space_disclosure(terminal, "Workspace", True)
        terminal.send(b"/")
        terminal.paste("Design")
        terminal.read(0.15)
        sidebar = sidebar_text(terminal)
        if "Maya Chen" in sidebar or "Design & ideas" not in sidebar:
            raise AssertionError("slash did not focus the room filter")
        terminal.send(b"\rj\r")  # Results, next row (Design), then its composer.
        terminal.wait_text("Sidebar disclosure draft")
        terminal.send(b"\x00/")
        terminal.send(b"\x1b")  # Clear the filter and return to the rooms list.
        terminal.read(0.15)
        terminal.wait_text("Maya Chen")
        terminal.send(b"\x00")  # Return to the composer.
        print("PASS: Ctrl+Space, h/l, slash search, j, Enter, and Escape navigate rooms and preserve the draft")
        terminal.click("Maya Chen")
        terminal.wait_text("Hey! This is a direct conversation.")
        print("PASS: room clicks switch conversations")

        # The active composer accepts text immediately. Test a visible button as well as Enter.
        terminal.send(b"\x0c")  # Ctrl+L
        emoji_smoke(terminal)
        attachment_smoke(terminal)
        terminal.paste("PTY demo message")
        terminal.click("Send")
        terminal.wait_text("Message queued")
        terminal.wait_text("PTY demo message")
        print("PASS: composer and Send button queue a demo message")

        terminal.send(b"\x0c")
        terminal.paste("Unsent reaction draft")
        terminal.send(b"\x0b")  # Ctrl+K: focus the latest message.
        terminal.wait_text("r reply")
        terminal.send(b"y")
        terminal.wait_text("Copied message")
        if base64.b64encode(b"PTY demo message") not in terminal.output or b"\x1b]52;" not in terminal.output:
            raise AssertionError("copy did not emit the selected message through the terminal clipboard")
        terminal.send(b"r")
        terminal.wait_text("Message · reply")
        terminal.send(b"\x1b")  # Cancel the reply while retaining the original draft.
        terminal.read(0.1)
        terminal.send(b"\x0b")
        terminal.send(b"e")
        terminal.wait_text("React to message")
        terminal.send(b"\x1b")
        terminal.read(0.1)
        terminal.send(b"\r")
        terminal.wait_text("Message actions")
        terminal.send(b"\x1b")
        terminal.read(0.1)
        terminal.send(b"\x1b")
        terminal.read(0.1)
        terminal.wait_text("Unsent reaction draft")
        print("PASS: Ctrl+K selects a message; y copies, r replies, e reacts, and Enter opens actions without sending the draft")
        terminal.click("PTY demo message")
        terminal.wait_text("React")
        terminal.click("React")
        terminal.wait_text("React to message")
        terminal.paste("tada")
        terminal.wait_text("🎉")
        terminal.send(b"\r")
        terminal.wait_text("🎉 1")
        terminal.wait_text("Unsent reaction draft")
        if "React to message" in terminal.screen.text():
            raise AssertionError("choosing a reaction left the picker open")
        _, message_row = terminal.screen.locate("PTY demo message")
        _, reaction_row = terminal.screen.locate("🎉 1")
        if not 0 < reaction_row - message_row <= 2:
            raise AssertionError("the chosen reaction was not attached to the selected message")
        _, composer_row = terminal.screen.locate("Message")
        _, draft_row = terminal.screen.locate("Unsent reaction draft")
        if not composer_row < draft_row < composer_row + 5:
            raise AssertionError("reacting sent or moved the unsent composer draft")
        print("PASS: React searches emoji and attaches 🎉 to the selected message without sending its draft")

        terminal.click("Who reacted")
        terminal.wait_text("@you:example.org")
        terminal.wait_text("includes you")
        _, participant_row = terminal.screen.locate("@you:example.org")
        if participant_row == 0 or "You" not in "".join(terminal.screen.cells[participant_row - 1]):
            raise AssertionError("the participant's Matrix ID was not paired with its display name")
        terminal.send(b"\x1b")
        terminal.wait_text("Unsent reaction draft")
        if "@you:example.org" in terminal.screen.text():
            raise AssertionError("Escape left the reaction participant list open")
        print("PASS: Who reacted shows the selected message's participant name and Matrix ID")

        terminal.click("🎉 1")
        terminal.wait_text("Reaction removed")
        if "🎉 1" in terminal.screen.text():
            raise AssertionError("clicking my existing reaction did not remove its chip")
        terminal.wait_text("PTY demo message")
        _, composer_row = terminal.screen.locate("Message")
        _, draft_row = terminal.screen.locate("Unsent reaction draft")
        if not composer_row < draft_row < composer_row + 5:
            raise AssertionError("removing a reaction sent or moved the unsent composer draft")
        print("PASS: clicking an existing reaction toggles off only my reaction and preserves the draft")

        terminal.send(b"\x10")  # Ctrl+P
        terminal.wait_text("Command palette")
        terminal.paste("Appearance: Light")
        terminal.send(b"\r")
        terminal.wait_text("Appearance: Light")
        print("PASS: keyboard command palette changes appearance")

        terminal.send(b"\x06")  # Ctrl+F
        terminal.paste("no-match-pty-12876")
        terminal.wait_text("No messages match your search.")
        terminal.send(b"\x1b")
        terminal.read(0.1)
        terminal.wait_text("PTY demo message")
        print("PASS: conversation search filters and Escape restores messages")

        terminal.resize(82, 28)
        terminal.wait_text("Maya Chen")
        terminal.resize(120, 36)
        terminal.wait_text("PTY demo message")
        print("PASS: resize preserves conversation")
        if capture:
            capture.write_text(terminal.screen.text() + "\n")

        # A tall offline message verifies real control bytes scroll inside a selected card.
        terminal.send(b"\x0c\x15")  # Focus composer, then its native Ctrl+U clear-to-start.
        terminal.paste("\n".join(f"Half-page fixture line {line:03}" for line in range(160)))
        terminal.send(b"\x1b[13;5u")  # Ctrl+Enter submits the multiline demo message.
        terminal.wait_text("Half-page fixture line 159")
        terminal.send(b"\x0b")
        terminal.wait_text("Half-page fixture line 000")
        before = min(map(int, re.findall(r"Half-page fixture line (\d+)", terminal.screen.text())))
        terminal.send(b"\x04")  # Ctrl+D in message focus.
        terminal.read(0.15)
        after = min(map(int, re.findall(r"Half-page fixture line (\d+)", terminal.screen.text())))
        if after - before < 5:
            raise AssertionError("Ctrl+D failed to jump multiple rendered rows inside a tall message")
        terminal.send(b"\x15")  # Ctrl+U now pages, rather than clearing a composer draft.
        terminal.wait_text("Half-page fixture line 000")
        print("PASS: raw Ctrl+D/Ctrl+U jump half-pages inside a tall selected message")

        terminal.send(b"\x11")  # Ctrl+Q
        deadline = time.monotonic() + 6
        while terminal.process.poll() is None and time.monotonic() < deadline: terminal.read(0.05)
        terminal.read(0.1)
        if terminal.process.poll() != 0:
            raise AssertionError(f"Ctrl+Q exit code: {terminal.process.poll()}\n{terminal.screen.text()}")
        if ENTER_ALT not in terminal.output or LEAVE_ALT not in terminal.output:
            raise AssertionError("alternate screen was not both entered and left")
        if terminal.output.rfind(LEAVE_ALT) < terminal.output.rfind(ENTER_ALT):
            raise AssertionError("alternate screen was reentered after restoration")
        if termios.tcgetattr(terminal.slave) != terminal.before:
            raise AssertionError("terminal termios were not restored")
        if any(fcntl.fcntl(fd, fcntl.F_GETFL) & os.O_NONBLOCK for fd in (terminal.slave, terminal.input)):
            raise AssertionError("terminal file status flags were not restored")
        print("PASS: Ctrl+Q restores alternate screen, termios, and file flags")
    finally:
        terminal.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", nargs="?", type=Path, default=Path(__file__).resolve().parent.parent / "target/debug/ode")
    parser.add_argument("--capture", type=Path, help="write the final visible screen as plain text")
    args = parser.parse_args()
    try:
        smoke(args.executable.resolve(), args.capture)
    except (OSError, AssertionError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
