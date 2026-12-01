#!/usr/bin/env python3
"""Run the loopback mirror recovery and striping prototype.

Usage: python tools/bench/mirrors.py [--repetitions 3]
Uses simulated independent links and a shared bottleneck. No live mirrors.
"""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
import hashlib
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import re
import statistics
import threading
import time

MIB = 1024 * 1024
CHUNK = 64 * 1024
FAST_RATE = 8 * MIB
SLOW_RATE = 4 * MIB


class InvalidContent(ValueError):
    pass


class Link:
    def __init__(self, rate):
        self.rate = rate
        self.available = 0
        self.lock = threading.Lock()

    def send(self, size):
        with self.lock:
            self.available = max(self.available, time.monotonic()) + size / self.rate
            ready = self.available
        time.sleep(max(0, ready - time.monotonic()))


@contextmanager
def mirror(payload, link, drop_after=None):
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            match = re.fullmatch(r"bytes=(\d+)-(\d+)", self.headers.get("Range", ""))
            if self.path != "/file" or not match:
                self.send_error(400)
                return
            start, end = map(int, match.groups())
            if start > end or end >= len(payload):
                self.send_error(416)
                return
            requests.append((start, end))
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{end}/{len(payload)}")
            self.send_header("Content-Length", str(end - start + 1))
            self.end_headers()
            stop = end + 1
            if drop_after is not None:
                stop = min(stop, start + drop_after)
            for offset in range(start, stop, CHUNK):
                chunk = payload[offset:min(offset + CHUNK, stop)]
                link.send(len(chunk))
                self.wfile.write(chunk)

        def log_message(self, *_args):
            pass

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.02})
        thread.start()
        try:
            yield server.server_port, requests
        finally:
            server.shutdown()
            thread.join()


def fetch(port, start, end, size):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        # Each origin gets a fresh request containing only its requested byte range.
        connection.request("GET", "/file", headers={"Range": f"bytes={start}-{end}"})
        response = connection.getresponse()
        if (response.status != 206 or
                response.getheader("Content-Range") != f"bytes {start}-{end}/{size}" or
                response.length != end - start + 1):
            raise ValueError("unexpected range response")
        return response.read()
    except http.client.IncompleteRead as exc:
        return exc.partial
    finally:
        connection.close()


def sha256(payload):
    return hashlib.sha256(payload).digest()


def valid(payload, size, digest):
    return len(payload) == size and (digest is None or sha256(payload) == digest)


def recover(endpoints, size, digest):
    payload = b""
    for endpoint in endpoints:
        start = len(payload) if digest is not None else 0
        payload = payload[:start] + fetch(endpoint, start, size - 1, size)
        if valid(payload, size, digest):
            return payload
        if len(payload) == size and start:
            # A bad combined digest cannot establish which endpoint sent bad bytes.
            payload = fetch(endpoint, 0, size - 1, size)
            if valid(payload, size, digest):
                return payload
        if len(payload) == size:
            payload = b""
    raise InvalidContent("mirrors exhausted before receiving valid content")


def striped(fast, slow, size, digest):
    if digest is None:
        raise ValueError("striping requires a trusted digest")
    # The fixture knows the independent link rates. Production would have to measure them.
    split = size * FAST_RATE // (FAST_RATE + SLOW_RATE)
    with ThreadPoolExecutor(max_workers=2) as pool:
        head = pool.submit(fetch, fast, 0, split - 1, size)
        tail = pool.submit(fetch, slow, split, size - 1, size)
        payload = head.result() + tail.result()
    if not valid(payload, size, digest):
        raise InvalidContent("striped content failed verification")
    return payload


def check_recovery(payload, digest):
    size = len(payload)
    cutoff = size // 4
    with ExitStack() as stack:
        primary, _ = stack.enter_context(mirror(payload, Link(FAST_RATE), drop_after=cutoff))
        good, requests = stack.enter_context(mirror(payload, Link(FAST_RATE)))
        for trusted, expected_start in ((digest, cutoff), (None, 0)):
            result = recover([primary, good], size, trusted)
            if not valid(result, size, digest) or requests[-1] != (expected_start, size - 1):
                raise ValueError("recovery did not fetch the expected bytes")
        wrong = bytes([payload[0] ^ 1]) + payload[1:]
        corrupt, _ = stack.enter_context(mirror(wrong, Link(FAST_RATE), drop_after=cutoff))
        result = recover([corrupt, good], size, digest)
        if not valid(result, size, digest) or requests[-2:] != [(cutoff, size - 1), (0, size - 1)]:
            raise ValueError("invalid combined content was not replaced")
        complete_corrupt, _ = stack.enter_context(mirror(wrong, Link(FAST_RATE)))
        try:
            striped(complete_corrupt, good, size, digest)
        except InvalidContent:
            pass
        else:
            raise ValueError("invalid striped content was accepted")
    print("Recovery verified: trusted resume, full restart without digest, restart after bad digest")
    print("Striping verified: corrupted content rejected")


def measure(payload, digest, repetitions, shared):
    size = len(payload)
    fast_link = Link(FAST_RATE)
    slow_link = fast_link if shared else Link(SLOW_RATE)

    def single_mirror(port):
        if not valid(fetch(port, 0, size - 1, size), size, digest):
            raise ValueError("single-mirror content failed verification")

    with mirror(payload, fast_link) as (fast, _), mirror(payload, slow_link) as (slow, _):
        methods = {
            "fast": lambda: single_mirror(fast),
            "slow": lambda: single_mirror(slow),
            "striped": lambda: striped(fast, slow, size, digest),
        }
        samples = {name: [] for name in methods}
        cases = list(methods)
        for run in range(repetitions):
            offset = run % len(cases)
            for name in cases[offset:] + cases[:offset]:
                start = time.perf_counter()
                methods[name]()
                samples[name].append(time.perf_counter() - start)
    label = "Shared bottleneck" if shared else "Independent links"
    single = min(("fast", "slow"), key=lambda name: statistics.median(samples[name]))
    speedups = [base / stripe for base, stripe in zip(samples[single], samples["striped"])]
    print(f"{label}: fastest single {single} ({statistics.median(samples[single]):.3f}s median), "
          f"striped {statistics.median(samples['striped']):.3f}s median")
    print("  Paired speedup:", ", ".join(f"{ratio:.2f}x" for ratio in speedups))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repetitions", type=int, default=3)
    args = parser.parse_args()
    if args.repetitions < 1:
        parser.error("--repetitions must be positive")
    payload = hashlib.shake_256(b"Swoopdl mirror benchmark fixture").digest(4 * MIB)
    digest = sha256(payload)
    check_recovery(payload, digest)
    print(f"Fixture: {len(payload) // MIB} MiB, SHA-256 {digest.hex()}")
    measure(payload, digest, args.repetitions, shared=False)
    measure(payload, digest, args.repetitions, shared=True)


if __name__ == "__main__":
    main()
