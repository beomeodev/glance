"""POSIX-only experiment. Fresh interactive zsh, synthetic co functions, no SSH or tmux."""
import argparse
import fcntl
import os
import pty
import select
import shutil
import signal
import struct
import sys
import tempfile
import termios
import time
from pathlib import Path

# Only the test parent can write this pipe. Messages are complete, short lines.
# Real transport would need bounded non-blocking framing and route validation.
RC = r"""
bindkey -e
setopt zle
source "$HOME/copy_widget.zsh" || exit 1
PROMPT="test> "
typeset -gi calls=0
# Synthetic sequence only. Never interpret a received number as arithmetic.
typeset -gi prompt_id=100
co1() { (( calls += 1 )) }
co2() { (( calls += 10 )) }
co3() { (( calls += 100 )) }
co4() { (( calls += 1000 )) }
co5() { (( calls += 10000 )) }
zle-line-init() {
  (( ++prompt_id ))
  BUFFER=$INITIAL
  typeset -gi first_history=$HISTCMD
  print -r -u $REPLY_FD -- ready
}
fixture_receive() {
  local packet
  IFS= read -r -u "$1" packet || { zle -F "$1"; return }
  local before=$BUFFER
  glance_dispatch "$packet"
  [[ $BUFFER == $before && $HISTCMD == $first_history ]] || calls=-1
  # Test-only state changes on our own fixture. A matching request must
  # consume its generation even if editing or a missing function blocks it.
  if [[ -n $INITIAL ]]; then
    case $prompt_id in
      106) BUFFER='' ;;
      107) unfunction co1 2>/dev/null ;;
      108) co1() { (( calls += 1 )) } ;;
    esac
  fi
  print -r -u $REPLY_FD -- $calls
}
zle -N zle-line-init
zle -N fixture_receive
zle -F -w $REQUEST_FD fixture_receive
"""


def receive(fd, expected, terminal):
    deadline = time.monotonic() + 3
    data = b""
    while not data.endswith(b"\n"):
        ready = select.select([fd, terminal], [], [], max(0, deadline - time.monotonic()))[0]
        # Drain prompt rendering so macOS can complete terminal mode changes.
        if not ready or time.monotonic() >= deadline:
            raise TimeoutError("no ZLE response")
        if terminal in ready:
            os.read(terminal, 4096)
        if fd not in ready:
            continue
        chunk = os.read(fd, 64)
        if not chunk:
            raise RuntimeError("zsh exited before replying")
        data += chunk
    if data.strip() != str(expected).encode():
        raise AssertionError(f"expected {expected}, got {data!r}")


ORDER = (4, 2, 5, 1, 3)


def frame(prompt, count):
    return f"{prompt:020}/{count}\n".encode("ascii")


def verify(zsh, directory, initial, frames):
    requests, sender = os.pipe()
    receiver, replies = os.pipe()
    pid, terminal = pty.fork()
    if not pid:
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 25, 80, 0, 0))
        os.set_inheritable(requests, True)
        os.set_inheritable(replies, True)
        os.execve(zsh, [zsh, "-d", "-i"], {
            "HOME": directory, "ZDOTDIR": directory, "PATH": "/nonexistent",
            "TERM": "xterm", "REQUEST_FD": str(requests), "REPLY_FD": str(replies),
            "INITIAL": initial,
        })
    os.close(requests)
    os.close(replies)
    try:
        receive(receiver, "ready", terminal)
        total = dispatches = refusals = 0

        def check(packet, accepted=None):
            nonlocal total, dispatches, refusals
            if os.write(sender, packet) != len(packet):
                raise RuntimeError("incomplete fixture write")
            if accepted is None:
                refusals += 1
            else:
                dispatches += 1
                total += 10 ** (accepted - 1)
            receive(receiver, total, terminal)

        valid = frame(101, 1)
        for packet in [b"\n", frame(100, 1), frame(102, 1), b"101/1\n", valid[1:],
                       b"0" + valid, frame(101, 0), frame(101, 6), valid[:-1] + b" extra\n",
                       b" " + valid, valid[:-1] + b" \n", valid[:-1] + b"\t\n",
                       valid[:-1] + b"\r\n", valid[:-2] + b"11\n"]:
            check(packet)
        for i, n in enumerate(ORDER):
            # Forward the original Rust bytes unchanged to both fixtures.
            packet = frames[i * 23:(i + 1) * 23]
            check(packet, None if initial else n)
            check(packet)  # exact replay
            check(frame(101 + i, n % 5 + 1))
        if initial:
            # The fixture cleared its test buffer after the last refusal.
            check(frame(105, 3))
            check(frame(106, 1), 1)
            check(frame(107, 1))  # co1 removed
            check(frame(107, 1))  # co1 restored but token already spent
            check(frame(108, 1), 1)
        return dispatches, refusals
    finally:
        # Reap only this test child. Nothing is ever written to its PTY.
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        for fd in (sender, receiver, terminal):
            os.close(fd)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust-frames", action="store_true")
    expected = b"".join(frame(101 + i, n) for i, n in enumerate(ORDER))
    frames = sys.stdin.buffer.read(len(expected) + 1) if parser.parse_args().rust_frames else expected
    if frames != expected:
        raise SystemExit("invalid Rust fixture frames")
    executable = shutil.which("zsh")
    if not executable:
        raise SystemExit("zsh required")
    with tempfile.TemporaryDirectory() as home:
        Path(home, ".zshrc").write_text(RC)
        shutil.copyfile(Path(__file__).with_name("copy_widget.zsh"), Path(home, "copy_widget.zsh"))
        empty = verify(executable, home, "", frames)
        editing = verify(executable, home, "synthetic", frames)
    print(f"ZLE fixture passed: {empty[0] + editing[0]} dispatches, "
          f"{empty[1] + editing[1]} refusals, dispatch preserved buffer and history")
