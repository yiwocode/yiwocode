"""Linux release probe for numbered Mock output and authenticated replay.

An isolated fixture writer represents the append boundary. The agent never
opens the database. Run explicitly outside the standard build checks.
"""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import socket
import sqlite3
import statistics
import subprocess
import sys
import threading
import time


COUNT = 384
SIZE = 16384
BATCH = 8
FAIL_AT = BATCH + 4


def payload(index):
    return f"{index:06d}".ljust(SIZE, "x")


def agent():
    count = int(sys.argv[2])
    require(count in (COUNT, 2 * BATCH))
    for index in range(count):
        print(time.monotonic_ns(), payload(index), flush=True)
    print("end", flush=True)
    # Keep the child available for measurement until the final sample.
    sys.stdin.buffer.read(1)


def require(condition):
    if not condition:
        raise RuntimeError("incomplete Mock stream or inconsistent replay")


def sample(proc):
    return (sum(proc.cpu_times()[:2]), proc.memory_info().rss, proc.io_counters().write_bytes,
            proc.io_counters().read_bytes)


def delta(proc, before):
    end = sample(proc)
    return dict(cpu_ms=round(1000 * (end[0] - before[0]), 3), rss_bytes=end[1],
                writes_bytes=end[2] - before[2], reads_bytes=end[3] - before[3],
                threads=proc.num_threads(), fds=proc.num_fds())


def receive(ws, count, terminal):
    arrivals = []
    deadline = time.monotonic() + 12
    for index in range(count):
        require(time.monotonic() < deadline)
        item = ws.read()
        require(item and item["seq"] == index + 2 and item["type"] == "message.delta"
                and item["payload"]["text"] == payload(index))
        arrivals.append(time.monotonic_ns())
    final = ws.read()
    require(final and final["seq"] == count + 2 and final["type"] == terminal)
    return arrivals


def append(db, seq, kind, text=None):
    db.execute("INSERT INTO events SELECT session_id,?,command_id,turn_id,?,recorded_at,?,"
               "revision,? FROM events WHERE seq=1",
               (seq, f"part-{seq}" if text else None, kind, json.dumps({"text": text}) if text else "{}"))
    db.execute("UPDATE sessions SET last_seq=?", (seq,))


def produce(db, child, count, fault):
    """Bound uncommitted batches and stop consuming output after an append failure."""
    stamps = []
    ingress = []
    committed = 0
    peak = 0
    for start in range(0, count, BATCH):
        batch = []
        for index in range(start, start + BATCH):
            data = child.stdout.readline(SIZE + 32)
            stamp, sep, body = data.partition(b" ")
            require(sep and body == payload(index).encode() + b"\n")
            stamps.append(int(stamp))
            ingress.append((time.monotonic_ns() - int(stamp)) / 1e6)
            batch.append(body[:-1].decode())
        peak = max(peak, len(batch))
        try:
            with db:
                for offset, text in enumerate(batch):
                    append(db, start + offset + 2, "message.delta", text)
        except sqlite3.IntegrityError as exc:
            if not fault or str(exc) != "fixture capacity":
                raise
            require(db.execute("SELECT last_seq FROM sessions").fetchone() == (committed + 1,))
            with db:
                append(db, committed + 2, "turn.failed")
            return stamps[:committed], ingress, peak
        committed += len(batch)
    require(not fault and child.stdout.readline(8) == b"end\n")
    with db:
        append(db, committed + 2, "turn.completed")
    return stamps, ingress, peak


def measure(test, psutil, stall, fault):
    server = psutil.Process(test.server_process.pid)
    driver = psutil.Process()
    test.request(test.address, test.path, 202, test.member, test.command)
    fast = test.connect(test.member)
    slow_headers = test.login(test.address, "member")
    require(slow_headers != test.member)
    slow = test.connect(slow_headers)
    peer = slow.conn.getsockname()
    for ws in fast, slow:
        ws.send(test.subscribe)
        require(ws.read()["highSeq"] == 1 and ws.read()["seq"] == 1)

    def connected():
        return any(c.raddr == peer for c in server.net_connections(kind="tcp"))

    def disk():
        return sum(p.stat().st_size for p in test.db.parent.iterdir() if p.is_file())

    require(connected())
    count = 2 * BATCH if fault else COUNT
    expected = BATCH if fault else count
    terminal = "turn.failed" if fault else "turn.completed"
    metrics = dict(stall=stall, fault=fault, terminal=terminal, count=expected,
                   receiver_bytes=slow.conn.getsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF))
    service_before, driver_before, size = sample(server), sample(driver), disk()
    with closing(sqlite3.connect(test.db, timeout=2)) as db, ThreadPoolExecutor(2) as pool:
        db.execute("PRAGMA foreign_keys=ON")
        if fault:
            db.execute(f"CREATE TEMP TRIGGER capacity BEFORE INSERT ON events WHEN NEW.seq={FAIL_AT} "
                       "AND NEW.kind='message.delta' BEGIN SELECT RAISE(ABORT,'fixture capacity'); END")
        fast_result = pool.submit(receive, fast, expected, terminal)
        if not stall:
            slow_result = pool.submit(receive, slow, expected, terminal)
        started = time.monotonic_ns()
        with subprocess.Popen([sys.executable, "-I", "-B", __file__, "--agent", str(count)],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, env={},
                              cwd=test.parent) as child:
            timer = threading.Timer(12, child.kill)
            timer.start()
            try:
                proc = psutil.Process(child.pid)
                stamps, ingress, peak = produce(db, child, count, fault)
                metrics["agent"] = delta(proc, (0, 0, 0, 0))
                metrics["ingress_ms"] = statistics.median(ingress)
                metrics["producer_ms"] = (time.monotonic_ns() - started) / 1e6
                child.stdin.close()
                require(child.wait(timeout=3) == 0)
            finally:
                timer.cancel()
                timer.join()
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=3)
        arrivals = fast_result.result(timeout=10)
        require(len(stamps) == len(arrivals) == expected and peak == BATCH)
        metrics["pending_peak"] = peak
        metrics["fast_last_delta_ms"] = (arrivals[-1] - started) / 1e6
        lags = [(a - b) / 1e6 for a, b in zip(arrivals, stamps, strict=True)]
        metrics["fast_p50_ms"] = statistics.median(lags)
        percentiles = statistics.quantiles(lags, n=100, method="inclusive")
        metrics["fast_p95_ms"] = percentiles[94]
        metrics["fast_p99_ms"] = percentiles[98]
        metrics["fast_max_ms"] = max(lags)
        if not stall:
            slow_result.result(timeout=10)
        else:
            deadline = time.monotonic() + 4
            while connected() and time.monotonic() < deadline:
                time.sleep(0.01)
            require(not connected())
        require(db.execute("SELECT count(*),max(seq) FROM events").fetchone() == (expected + 2, expected + 2))
        metrics["wall_ms"] = (time.monotonic_ns() - started) / 1e6
        metrics["service"] = delta(server, service_before)
        metrics["driver"] = delta(driver, driver_before)
        metrics["store_growth_bytes"] = disk() - size
    if stall:
        resumed = test.connect(slow_headers)
        resumed.send(dict(test.subscribe, afterSeq=1))
        require(resumed.read()["highSeq"] == expected + 2)
        receive(resumed, expected, terminal)
        metrics["replayed"] = expected
    return metrics


def main():
    if not sys.platform.startswith("linux"):
        raise RuntimeError("Linux counters required")
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import bootstrap
    import test_server
    import test_subscriptions
    env = bootstrap.environment(bootstrap.BUILD)
    sys.dont_write_bytecode = True
    os.environ["TMP"] = str(bootstrap.BUILD / "tmp")
    sys.path.insert(0, str(bootstrap.monitor(bootstrap.host(), env, True)))
    import psutil
    test_server.SERVER = Path(sys.argv[1]).resolve(strict=True)
    for stall, fault in [(False, False), (True, False), (False, True)]:
        case = test_subscriptions.SubscriptionTests()
        try:
            case.setUp()
            report = measure(case, psutil, stall, fault)
        finally:
            require(case.doCleanups())
        print(json.dumps(report), flush=True)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--agent":
        agent()
    else:
        main()
