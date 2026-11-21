"""Shared Unix PTY support for the remaining Python media smoke tests.

Offline widget scenarios now live in tests/terminal-harness/tests/widget_client.rs.
"""

import codecs
import fcntl
import os
import re
import select
import signal
import struct
import subprocess
import termios
import time
import unicodedata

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
