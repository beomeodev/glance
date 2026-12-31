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
  if [[ $packet == "$prompt_id"/[1-5] &&
        $CONTEXT == start && -z $BUFFER && $KEYMAP == main &&
        $PENDING == 0 && $KEYS_QUEUED_COUNT == 0 && $REGION_ACTIVE == 0 ]]; then
    (( ++prompt_id ))
    case $packet in
      */1) co1 ;;
      */2) co2 ;;
      */3) co3 ;;
      */4) co4 ;;
      */5) co5 ;;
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
        total = dispatches = refusals = 0

        def check(packet, accepted=None):
            nonlocal total, dispatches, refusals
            os.write(sender, (packet + "\n").encode())
            if accepted is None:
                refusals += 1
            else:
                dispatches += 1
                total += 10 ** (accepted - 1)
            receive(receiver, total, terminal)

        for packet in ["", "100/1", "102/1", "0101/1", "101/0", "101/6",
                       "101/1 extra", " 101/1", "101/1 ", "101/1\t"]:
            check(packet)
        prompt_id = 101
        for n in (4, 2, 5, 1, 3):
            packet = f"{prompt_id}/{n}"
            check(packet, None if initial else n)
            check(packet)  # exact replay
            check(f"{prompt_id}/{n % 5 + 1}")  # same identifier, different action
            if not initial:
                prompt_id += 1
        return dispatches, refusals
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
        empty = verify(executable, home, "")
        editing = verify(executable, home, "synthetic")
    print(f"ZLE fixture passed: {empty[0] + editing[0]} dispatches, "
          f"{empty[1] + editing[1]} refusals, buffer and history unchanged")
