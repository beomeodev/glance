"""Opt-in test of a reviewed, trusted copyout.zsh on macOS.

Run with --source /path/to/copyout.zsh. The fixture is not a sandbox for
arbitrary scripts. A private tmux client writes only to a disposable PTY.
Neither the captured terminal stream nor its OSC 52 data may be printed.
Use --rust-frames with the five fixture requests piped to stdin to exercise
the shared ZLE widget in the same isolated pane.
"""
import argparse
import base64
import errno
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import shutil
import signal
import socket
import stat
import struct
import subprocess
import tempfile
import termios
import time


CONFIG = """set -g status off
set -s set-clipboard external
set -as terminal-features ",xterm*:clipboard"
"""

# The pane runs zsh -df or zsh -di with a test-only .zshrc. Never write to a PTY or
# execute any command captured from history. Exercise both capture hooks
# explicitly around synthetic pane output, then the real copy functions.
PANE = r"""
[[ $HOME == "$ZDOTDIR" && -z $SSH_TTY && -n $TMUX_PANE &&
   ${TMUX%%,*} == "$TEST_SOCKET" ]] || exit 1
unset HISTFILE
tmux() { command "$TEST_TMUX" -N -S "$TEST_SOCKET" "$@" }
[[ $(tmux list-clients -F '#{session_name}:#{session_windows}:#{window_panes}') == probe:1:1 ]] || exit 1
source "$TEST_SOURCE" || exit 1
(( ${#_co_cmd} == 0 && ${#_co_out} == 0 )) || exit 1
co1
(( $? == 1 )) || exit 1
for i in 1 2 3 4 5 6; do
    print -r -- "fixture-$i"
    _co_pre "fixture-$i" || exit 1
    print -r -- "sample-$i"
    _co_post || exit 1
    [[ ${_co_cmd[1]} == "fixture-$i" && ${_co_out[1]} == "sample-$i" ]] || exit 1
    if (( i == 1 )); then
        co2
        (( $? == 1 )) || exit 1
    fi
done
(( ${#_co_cmd} == 5 && ${#_co_out} == 5 )) || exit 1
check_buffers() {
    local buffers
    buffers=$(tmux list-buffers -F '#{buffer_name}') || exit 1
    [[ -z $buffers ]] || exit 1
}
"""

DIRECT = r"""
[[ ! -o interactive ]] || exit 1
for action in co1 co2 co3 co4 co5; do
    "$action" || exit 1
    check_buffers
done
print -r -- done > "$HOME/result"
"""

ZLE = r"""
[[ -o interactive && -S "$HOME/requests" ]] || exit 1
zmodload zsh/net/socket && zmodload zsh/system || exit 1
source "$HOME/copy_widget.zsh" || exit 1
bindkey -e
setopt zle
PROMPT='fixture> '
zsocket "$HOME/requests" || exit 1
typeset -gi request_fd=$REPLY
typeset -g partial=''
zle-line-init() {
    typeset -gi prompt_id=101 first_history=$HISTCMD received=0
    zle -F -w "$request_fd" fixture_receive || exit 1
}
fixture_receive() {
    # One bounded read per callback. An incomplete frame must not block the
    # editor. The parent waits for a receipt before sending the next chunk.
    local chunk
    local -i n
    sysread -t 0 -i "$1" -s "$((23 - ${#partial}))" -c n chunk || exit 1
    (( n > 0 && ${#chunk} == n )) || exit 1
    partial+=$chunk
    if (( ${#partial} < 23 )); then
        print -rn -u "$1" -- . || exit 1
        return
    fi
    [[ $KEYMAP == main && $partial == *$'\n' ]] || exit 1
    glance_dispatch "${partial%$'\n'}" || exit 1
    partial=''
    (( ++received ))
    (( prompt_id == 101 + received && HISTCMD == first_history )) || exit 1
    [[ -z $BUFFER ]] || exit 1
    check_buffers
    print -rn -u "$1" -- + || exit 1
    if (( received == 5 )); then
        zle -F "$1"
        exec {request_fd}>&-
        print -r -- done > "$HOME/result"
        # No keystrokes or accept-line. Detach this fixture's sole client.
        tmux detach-client -s probe
    fi
}
zle -N zle-line-init
zle -N fixture_receive
"""

RUST_ORDER = (4, 2, 5, 1, 3)


def read_requests():
    # Accept only this exact synthetic sequence, including LF and EOF.
    if not stat.S_ISFIFO(os.fstat(0).st_mode):
        raise SystemExit("--rust-frames requires a pipe")
    expected = b"".join(f"{i:020d}/{n}\n".encode("ascii")
                        for i, n in enumerate(RUST_ORDER, 101))
    data = b""
    deadline = time.monotonic() + 12
    while len(data) <= len(expected):
        wait = deadline - time.monotonic()
        if wait <= 0 or not select.select([0], [], [], wait)[0]:
            raise TimeoutError("fixture request pipe timed out")
        chunk = os.read(0, len(expected) + 1 - len(data))
        if not chunk:
            break
        data += chunk
    if data != expected:
        raise SystemExit("invalid fixture request sequence")
    return data


def exchange(listener, requests, deadline):
    # The socket is confined to the temporary home. Force the first frame to
    # arrive in pieces, including an isolated LF. A blocking read would time out.
    listener.settimeout(max(0, deadline - time.monotonic()))
    with listener.accept()[0] as peer:
        chunks = [(requests[:1], b"."), (requests[1:22], b"."),
                  (requests[22:23], b"+"), (requests[23:], b"++++")]
        for chunk, expected in chunks:
            peer.settimeout(max(0, deadline - time.monotonic()))
            peer.sendall(chunk)
            for ack in expected:
                if peer.recv(1) != bytes([ack]):
                    raise RuntimeError("unexpected ZLE receipt")


def capture(tmux, zsh, source, home, listener=None, requests=None):
    server_path = str(home / "server")
    env = {
        "HOME": str(home), "ZDOTDIR": str(home), "SHELL": zsh,
        "PATH": "/usr/bin:/bin", "TERM": "xterm-256color",
        "TEST_TMUX": tmux, "TEST_SOCKET": server_path, "TEST_SOURCE": str(source),
        "COPYOUT_ACTIVE": "1", "CO_DISABLE": "1",
    }
    config = home / "tmux.conf"
    config.write_text(CONFIG)
    if listener is not None:
        shutil.copyfile(Path(__file__).with_name("copy_widget.zsh"), home / "copy_widget.zsh")
        (home / ".zshrc").write_text(PANE + ZLE)
        args = ["-di"]
    else:
        script = home / "pane.zsh"
        script.write_text(PANE + DIRECT)
        args = ["-df", str(script)]
    client = [tmux, "-S", server_path, "-f", str(config), "-u",
              "new-session", "-s", "probe", zsh, *args]
    pid, master = pty.fork()
    if pid == 0:
        try:
            os.chdir(home)
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 92, 0, 0))
            os.execve(tmux, client, env)
        finally:
            os._exit(127)

    data = bytearray()
    deadline = time.monotonic() + 12
    try:
        if listener is not None:
            exchange(listener, requests, deadline)
        while True:
            wait = deadline - time.monotonic()
            if wait <= 0 or not select.select([master], [], [], wait)[0]:
                raise TimeoutError("private tmux client timed out")
            try:
                chunk = os.read(master, 8192)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not chunk:
                break
            data.extend(chunk)
            if len(data) > 128 * 1024:
                raise RuntimeError("unexpectedly large terminal stream")
    finally:
        os.close(master)
        if not os.waitpid(pid, os.WNOHANG)[0]:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        if os.path.exists(server_path):
            subprocess.run(
                [tmux, "-N", "-S", server_path, "kill-server"], env=env,
                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL, timeout=2, check=False,
            )
    result = home / "result"
    if not result.is_file() or result.read_bytes() != b"done\n":
        raise RuntimeError("private pane capture or buffer checks failed")
    return data


def verify(data, order=(1, 2, 3, 4, 5)):
    # The reviewed configuration uses xterm-style OSC 52, with either BEL
    # or ST as terminator. Compare encoded bytes without ever replaying them.
    prefix = b"\x1b]52;"
    frames = re.findall(rb"\x1b\]52;c?;([A-Za-z0-9+/]+=*)(?:\x07|\x1b\\)", data)
    if data.count(prefix) != 5 or len(frames) != 5:
        raise RuntimeError("expected exactly five clipboard frames")
    for count, payload in zip(order, frames):
        records = [f"$ fixture-{i}\nsample-{i}" for i in range(7 - count, 7)]
        expected = ("\n\n".join(records) + "\n").encode("ascii")
        if payload != base64.b64encode(expected):
            raise RuntimeError(f"co{count} payload mismatch")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path,
                        help="trusted local copyout.zsh to execute")
    parser.add_argument("--rust-frames", action="store_true",
                        help="read five fixture requests from a pipe and dispatch via ZLE")
    args = parser.parse_args()
    source = args.source.resolve()
    tmux, zsh = shutil.which("tmux"), shutil.which("zsh")
    if not tmux or not zsh or not source.is_file():
        parser.error("tmux, zsh and a trusted local copyout.zsh are required")
    requests = read_requests() if args.rust_frames else None
    # Short socket path even when macOS supplies a long TMPDIR.
    with tempfile.TemporaryDirectory(prefix="glance-co-", dir="/tmp") as directory:
        home = Path(directory)
        if requests:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
                listener.bind(str(home / "requests"))
                listener.listen(1)
                verify(capture(tmux, zsh, source, home, listener, requests), RUST_ORDER)
            print("PASS ZLE over Unix socket: 5 requests, prompt IDs advanced, buffer and history unchanged")
        else:
            verify(capture(tmux, zsh, source, home))
    print("PASS private tmux: 6 captures, 2 refusals, 5 ordered OSC 52 frames, 0 buffers left")
