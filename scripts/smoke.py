#!/usr/bin/env python3
"""Start forge in a real PTY and check that the workbench comes up (#158).

    scripts/smoke.py <forge command> <project dir>

Checks that the client draws, that a command typed in the shell pane runs in the
project directory, and that the server survives the client being killed. Then
quits it. Everything forge reads or writes goes to a scratch directory, so this
can't touch your own session or notes.
"""
import fcntl
import os
import pty
import re
import select
import signal
import socket
import struct
import sys
import tempfile
import termios
import time

forge, project = sys.argv[1], os.path.realpath(sys.argv[2])
scratch = tempfile.mkdtemp(prefix="cf")
# No XDG_RUNTIME_DIR: the $TMPDIR fallback is what a Mac uses.
os.environ.pop("XDG_RUNTIME_DIR", None)
os.environ["TMPDIR"] = scratch
os.environ["TERM"] = "xterm-256color"
os.environ.setdefault("USER", "user")
for var in ("XDG_STATE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "DDN_PROJECTS"):
    os.environ[var] = os.path.join(scratch, var.lower())
    os.mkdir(os.environ[var])
sock = os.path.join(scratch, f"codeforge-{os.environ['USER']}.sock")

pid, fd = pty.fork()
if pid == 0:
    os.execvp(forge, [forge, project])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 180, 0, 0))

out = b""
# Unchanged cells, blanks included, are skipped with a cursor move.
gap = rb"(?: |\x1b\[[0-9;]*[A-Za-z])+"
metrics = re.compile(rb"cpu" + gap + rb"\d+%" + gap + rb"ram" + gap + rb"\d+%")


def pump(seconds, done=lambda: False):
    """Read the screen until `done()` or the deadline; True if done."""
    global out
    end = time.time() + seconds
    while time.time() < end:
        if done():
            return True
        if select.select([fd], [], [], 0.2)[0]:
            try:
                out += os.read(fd, 65536)
            except OSError:
                break
    return done()


def alive():
    """Only with no client attached: any connection closing detaches it."""
    s = socket.socket(socket.AF_UNIX)
    try:
        s.connect(sock)
        return True
    except OSError:
        return False
    finally:
        s.close()


def quit_server():
    """Quit over the protocol, as an attached client pressing prefix + quit."""
    s = socket.socket(socket.AF_UNIX)
    try:
        s.connect(sock)
        for tag, data in ((1, struct.pack("<HH", 50, 180)), (2, b"\x01q")):
            s.sendall(struct.pack("<BI", tag, len(data)) + data)
            time.sleep(1)
    except OSError:
        pass  # already gone
    finally:
        s.close()
    time.sleep(2)


def check(ok, what):
    print(("ok    " if ok else "FAIL  ") + what, flush=True)
    if not ok:
        sys.stdout.write(repr(out[-3000:]) + "\n")
        quit_server()
        sys.exit(1)


check(pump(60, lambda: os.path.exists(sock)), "server created its socket")
check(pump(20, lambda: metrics.search(out)), "status bar shows cpu and ram")

# Click in every pane-sized region until the shell answers: which pane has focus
# and where the shell sits depend on the layout. A marker file proves it ran.
marker = os.path.join(scratch, "cwd")
ran = False
for row in (45, 38, 30):
    for col in (60, 100, 20, 150):
        os.write(fd, f"\x1b[<0;{col};{row}M\x1b[<0;{col};{row}m".encode())
        pump(0.5)
        os.write(fd, f"pwd -P > {marker}\r".encode())
        if pump(2, lambda: os.path.exists(marker) and os.path.getsize(marker) > 0):
            ran = True
            break
    if ran:
        break
check(ran, "shell pane runs a command")
got = open(marker).read().strip()
check(got == project, f"shell started in the project directory ({got})")

os.kill(pid, signal.SIGKILL)
os.close(fd)
os.waitpid(pid, 0)
time.sleep(2)
check(alive(), "server outlives the client")

quit_server()
check(not alive(), "quit stops the server")
