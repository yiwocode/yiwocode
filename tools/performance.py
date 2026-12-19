"""Measure a single local release server, without clients or agents."""

from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time


BUILD = Path(__file__).resolve().parents[1] / "build"
LISTEN = "127.0.0.1:0"


def validate(line):
    event = json.loads(line)
    if (event.get("event") != "ready"
            or not re.fullmatch(r"127\.0\.0\.1:[0-9]+", event.get("listen", ""))
            or not 0 < int(event["listen"].split(":")[1]) <= 65535):
        raise ValueError("Invalid server readiness event")


@contextmanager
def server(binary, data, timeout=30):
    env = {k: v for k, v in os.environ.items() if k.upper() in
           {"SYSTEMROOT", "WINDIR", "TMPDIR", "TMP", "TEMP", "HOME", "USERPROFILE"}}
    args = [binary, "--listen", LISTEN, "--data-dir", data]
    flags = subprocess.CREATE_NEW_PROCESS_GROUP if os.name == "nt" else 0
    start = time.perf_counter()
    with subprocess.Popen(args, env=env, creationflags=flags, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            timer = threading.Timer(10, child.kill)
            timer.start()
            try:
                validate(child.stdout.readline(4096))
                ready_ms = (time.perf_counter() - start) * 1000
            finally:
                timer.cancel()
                timer.join()
            # Keep the collector alive to reap the child and remove its data on timeout.
            expired = threading.Event()

            def expire():
                expired.set()
                child.kill()

            watchdog = threading.Timer(timeout, expire)
            watchdog.start()
            try:
                yield child, ready_ms
            finally:
                watchdog.cancel()
                watchdog.join()
            if expired.is_set():
                raise TimeoutError("Server measurement timed out")
            child.send_signal(signal.CTRL_BREAK_EVENT if os.name == "nt" else signal.SIGTERM)
            output, errors = child.communicate(timeout=10)
            if child.returncode or errors or json.loads(output) != {"event": "stopped"}:
                raise ValueError("Unclean server shutdown")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(timeout=5)


def footprint(directory):
    entries = [directory, *directory.rglob("*")]
    sizes = [path.stat() for path in entries]
    return dict(files=len(entries) - 1, logical_bytes=sum(s.st_size for s in sizes[1:]),
                allocated_bytes=sum(s.st_blocks * 512 for s in sizes)
                if hasattr(sizes[0], "st_blocks") else None)


def io_bytes(process):
    if sys.platform == "darwin":
        import ctypes

        # Darwin sys/resource.h, RUSAGE_INFO_V2. A UUID and 16 uint64 fields
        # precede the two disk byte counters. Keep the buffer 64-bit aligned.
        data = (ctypes.c_uint64 * 20)()
        lib = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        if lib.proc_pid_rusage(process.pid, 2, ctypes.byref(data)):
            raise OSError(ctypes.get_errno(), "Cannot read process disk counters")
        return data[18], data[19]
    io = process.io_counters()
    return io.read_bytes, io.write_bytes


def sample(process, seconds):
    rows = []
    start = time.perf_counter()
    for index in range(seconds + 1):
        deadline = start + index
        if index:
            time.sleep(max(0, deadline - time.perf_counter()))
        now = time.perf_counter()
        if index == 0:
            start = now
        if now - deadline >= 1:
            raise ValueError("Missed a sampling interval")
        if process.children():
            raise ValueError("Unexpected subprocess in idle scenario")
        with process.oneshot():
            cpu = process.cpu_times()
            read, write = io_bytes(process)
            rows.append(dict(seconds=now - start, user=cpu.user, system=cpu.system,
                             sampler=time.process_time(), rss=process.memory_info().rss,
                             threads=process.num_threads(), read=read, write=write,
                             handles=process.num_handles() if os.name == "nt" else process.num_fds()))
    return rows


def metrics(rows):
    first, last = rows[0], rows[-1]
    elapsed = last["seconds"] - first["seconds"]
    if elapsed <= 0:
        raise ValueError("Empty measurement window")

    def delta(key):
        if first[key] is None:
            return None
        diff = last[key] - first[key]
        if diff < 0:
            raise ValueError(f"Counter went backwards: {key}")
        return diff

    return dict(cpu_pct=100 * (delta("user") + delta("system")) / elapsed,
                sampler_pct=100 * delta("sampler") / elapsed,
                mean_rss=statistics.mean(r["rss"] for r in rows),
                peak_rss=max(r["rss"] for r in rows), final_rss=last["rss"],
                peak_threads=max(r["threads"] for r in rows),
                peak_handles=max(r["handles"] for r in rows),
                read_bytes=delta("read"), write_bytes=delta("write"))


def summary(results):
    values = {key: [row[key] for row in results] for key in results[0]}
    return {key: [min(v), statistics.median(v), max(v)] if None not in v else None
            for key, v in values.items()}


def host_info(psutil):
    partitions = [p for p in psutil.disk_partitions(all=True)
                  if BUILD.is_relative_to(p.mountpoint)]
    fs = max(partitions, key=lambda p: len(p.mountpoint)).fstype if partitions else None
    cpu = platform.processor()
    power = medium = None
    if sys.platform == "linux":
        info = Path("/proc/cpuinfo").read_text()
        model = re.search(r"^(?:model name|Hardware)\s*:\s*(.*)$", info, re.M)
        cpu = model[1] if model else platform.machine()
        governor = Path("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor")
        if governor.is_file():
            power = governor.read_text().strip()
        dev = BUILD.stat().st_dev
        disk = Path(f"/sys/dev/block/{os.major(dev)}:{os.minor(dev)}").resolve()
        for root in (disk, disk.parent):
            flag = root / "queue/rotational"
            if flag.is_file():
                medium = "rotational" if flag.read_text().strip() == "1" else "non-rotational"
                break
    elif sys.platform == "darwin":
        cpu = subprocess.check_output(["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"],
                                      timeout=5, text=True).strip()
    return dict(os=platform.system(), release=platform.release(), version=platform.version()
                if os.name == "nt" else platform.mac_ver()[0] or None, cpu=cpu,
                cores=psutil.cpu_count(), ram_bytes=psutil.virtual_memory().total,
                filesystem=fs, medium=medium, power=power)


def run(psutil, binary, warmup, seconds):
    with tempfile.TemporaryDirectory(dir=BUILD / "tmp") as tmp:
        data = Path(tmp) / "data"
        with server(binary, data) as (_, fresh):
            pass
        initial = footprint(data)
        with server(binary, data, timeout=warmup + seconds + 30) as (child, existing):
            process = psutil.Process(child.pid)
            time.sleep(warmup)
            rows = sample(process, seconds)
        final = footprint(data)
        result = dict(fresh_ms=fresh, existing_ms=existing, **metrics(rows), **initial)
        for key, value in initial.items():
            result["restart_delta_" + key] = None if value is None else final[key] - value
        return dict(metrics=result, samples=rows)


def main(monitor, mode, triple, rust, revision):
    if monitor:
        sys.path.insert(0, monitor)
    import psutil

    rounds, warmup, seconds = {"baseline": (5, 30, 600), "smoke": (1, 0, 2)}[mode]
    binary = BUILD / "target" / triple / "release" / ("yiwocoded.exe" if os.name == "nt" else "yiwocoded")
    report = dict(schema=1, mode=mode, revision=revision, target=triple, rust=rust,
                  python=platform.python_version(), psutil=psutil.__version__, host=host_info(psutil),
                  processes=1, profile="release --locked --workspace", listen=LISTEN, clients=0, agents=0,
                  executable_bytes=binary.stat().st_size, sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  warmup_s=warmup, idle_s=seconds, interval_s=1, rounds=[])
    report["empty_sampler"] = sample(psutil.Process(), 5 if mode == "baseline" else 1)
    for i in range(rounds):
        result = run(psutil, binary, warmup, seconds)
        report["rounds"].append(result)
        print(f"Round {i + 1}/{rounds}", json.dumps(result["metrics"]), flush=True)
    report["summary"] = summary([r["metrics"] for r in report["rounds"]])
    folder = BUILD / "reports" / "perf"
    folder.mkdir(exist_ok=True)
    output = folder / f"{mode}-{triple}.json"
    output.with_suffix(".tmp").write_text(json.dumps(report) + "\n", encoding="utf-8")
    output.with_suffix(".tmp").replace(output)


if __name__ == "__main__":
    main(*sys.argv[1:])
