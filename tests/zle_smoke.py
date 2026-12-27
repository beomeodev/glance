"""POSIX-only experiment. Fresh interactive zsh, synthetic co functions, no SSH or tmux."""
import fcntl
import os
import pty
import select
import shutil
import signal
import struct
import tempfile
import termios
import time
from pathlib import Path

# Only the test parent can write this pipe. Messages are complete, short lines.
# Real transport would need bounded non-blocking framing and route validation.
RC = r"""
bindkey -e
setopt zle
PROMPT="test> "
typeset -gi calls=0
co1() { (( calls += 1 )) }
co2() { (( calls += 10 )) }
co3() { (( calls += 100 )) }
co4() { (( calls += 1000 )) }
co5() { (( calls += 10000 )) }
zle-line-init() {
  BUFFER=$INITIAL
  typeset -gi first_history=$HISTCMD
  print -r -u $REPLY_FD -- ready
}
fixture_receive() {
  local packet
  read -r -u "$1" packet || { zle -F "$1"; return }
  if [[ $CONTEXT == start && -z $BUFFER && $KEYMAP == main &&
        $PENDING == 0 && $KEYS_QUEUED_COUNT == 0 && $REGION_ACTIVE == 0 ]]; then
    case $packet in
      current/1) co1 ;;
      current/2) co2 ;;
      current/3) co3 ;;
      current/4) co4 ;;
      current/5) co5 ;;
    esac
  fi
  [[ $BUFFER == $INITIAL && $HISTCMD == $first_history ]] || calls=-1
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


def verify(zsh, directory, initial):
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
        total = 0
        for packet in ["stale/1", "current/0", "current/6", "current/1 extra",
                       "current/1", "current/2", "current/3", "current/4", "current/5"]:
            os.write(sender, (packet + "\n").encode())
            if not initial and packet in {f"current/{i}" for i in range(1, 6)}:
                total += 10 ** (int(packet[-1]) - 1)
            receive(receiver, total, terminal)
    finally:
        # Reap only this test child. Nothing is ever written to its PTY.
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
        for fd in (sender, receiver, terminal):
            os.close(fd)


if __name__ == "__main__":
    executable = shutil.which("zsh")
    if not executable:
        raise SystemExit("zsh required")
    with tempfile.TemporaryDirectory() as home:
        Path(home, ".zshrc").write_text(RC)
        verify(executable, home, "")
        verify(executable, home, "synthetic")
    print("ZLE fixture passed: 5 dispatches, 13 refusals, buffer and history unchanged")
