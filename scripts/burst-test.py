#!/usr/bin/env python3
"""Open more connections than the door allows, then check the patient survived.

ROADMAP H6. The pre-registered arms, in order:
  (a) health answers 200 within 5 s of the burst ending
  (b) ESTABLISHED sockets on the listening process fall under 64 within 30 s
  (c) the process is the same pid it was before the burst (it did not die and get restarted)
  (d) at least one request was refused with 503 (a bound that never refuses is not a bound)

Usage: burst-test.py <origin> [connections] [path]
"""
import socket
import sys
import time
import urllib.parse

ORIGIN = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8031"
N = int(sys.argv[2]) if len(sys.argv) > 2 else 300
PATH = sys.argv[3] if len(sys.argv) > 3 else "/api/v1/recommend?seed=30788489&n=1"

host = urllib.parse.urlparse(ORIGIN).hostname
port = urllib.parse.urlparse(ORIGIN).port or 80


def listening_pid():
    """The pid behind the port, from /proc rather than from a tool that may not be installed."""
    want = f"{port:04X}"
    inodes = set()
    for table in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            with open(table) as fh:
                next(fh)
                for line in fh:
                    f = line.split()
                    if f[1].split(":")[1] == want and f[3] == "0A":  # 0A = LISTEN
                        inodes.add(f[9])
        except FileNotFoundError:
            continue
    for pid in __import__("os").listdir("/proc"):
        if not pid.isdigit():
            continue
        try:
            for fd in __import__("os").listdir(f"/proc/{pid}/fd"):
                target = __import__("os").readlink(f"/proc/{pid}/fd/{fd}")
                if target.startswith("socket:[") and target[8:-1] in inodes:
                    return int(pid)
        except (PermissionError, FileNotFoundError):
            continue
    return None


def established(pid):
    count = 0
    try:
        for fd in __import__("os").listdir(f"/proc/{pid}/fd"):
            try:
                if __import__("os").readlink(f"/proc/{pid}/fd/{fd}").startswith("socket:["):
                    count += 1
            except (PermissionError, FileNotFoundError):
                pass
    except (PermissionError, FileNotFoundError):
        return -1
    return count


def one():
    """One connection, one request, one status code (or the error that replaced it)."""
    try:
        sock = socket.create_connection((host, port), timeout=15)
        sock.sendall(
            f"GET {PATH} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n".encode()
        )
        data = sock.recv(64)
        sock.close()
        parts = data.split(b" ")
        return int(parts[1]) if len(parts) > 1 else 0
    except Exception as exc:  # noqa: BLE001 - the error IS the measurement
        return type(exc).__name__


def health(timeout=5.0):
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            sock = socket.create_connection((host, port), timeout=2)
            sock.sendall(f"GET /api/v1/health HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n".encode())
            head = sock.recv(32)
            sock.close()
            if b" 200 " in head:
                return True
        except Exception:  # noqa: BLE001
            pass
        time.sleep(0.2)
    return False


def main():
    import threading

    pid_before = listening_pid()
    results = []
    lock = threading.Lock()

    def run():
        r = one()
        with lock:
            results.append(r)

    threads = [threading.Thread(target=run) for _ in range(N)]
    t0 = time.time()
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    wall = time.time() - t0

    ok = sum(1 for r in results if r == 200)
    refused = sum(1 for r in results if r == 503)
    other = [r for r in results if r not in (200, 503)]
    print(f"  burst: {N} connections, {wall:.1f}s, {ok} ok, {refused} refused (503), {len(other)} other {other[:4]}")

    a = health(5.0)
    print(f"  (a) health within 5 s: {'PASS' if a else 'FAIL'}")

    pid_after = listening_pid()
    c = pid_after == pid_before and pid_before is not None
    print(f"  (c) same pid before/after: {'PASS' if c else f'FAIL pids {pid_before} -> {pid_after}'}")

    sockets = established(pid_after) if pid_after else -1
    deadline = time.time() + 30
    while sockets > 64 and time.time() < deadline:
        time.sleep(1)
        sockets = established(pid_after) if pid_after else -1
    b = 0 <= sockets <= 64
    print(f"  (b) sockets back under 64 within 30 s: {'PASS' if b else 'FAIL'} ({sockets})")

    d = refused > 0
    print(f"  (d) the bound refused something: {'PASS' if d else 'FAIL'} ({refused})")

    verdict = "BURST PASS" if (a and b and c and d) else "BURST FAIL"
    print(f"  {verdict}")
    return 0 if verdict.endswith("PASS") else 1


if __name__ == "__main__":
    sys.exit(main())
