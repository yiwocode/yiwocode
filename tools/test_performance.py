"""Offline checks for the idle baseline calculations and process boundary."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

from tools import performance as perf


class PerformanceTests(unittest.TestCase):
    def test_cpu_is_one_core_and_io_is_a_delta(self):
        first = dict(seconds=0, user=1, system=2, rss=10, threads=2, handles=3,
                     read=8, write=1, sampler=0)
        last = dict(first, seconds=2, user=2, system=2.5, rss=30, threads=1,
                    read=20, write=5, sampler=0.02)
        result = perf.metrics([first, last])
        self.assertEqual(result["cpu_pct"], 75)
        self.assertEqual(result["sampler_pct"], 1)
        self.assertEqual(result["mean_rss"], 20)
        self.assertEqual(result["peak_rss"], 30)
        self.assertEqual(result["peak_threads"], 2)
        self.assertEqual(result["read_bytes"], 12)
        self.assertEqual(result["write_bytes"], 4)
        self.assertRaises(ValueError, perf.metrics, [first, first])

    def test_round_summary_keeps_unknowns(self):
        rows = [dict(value=v, missing=None) for v in [9, 1, 8, 2, 3]]
        self.assertEqual(perf.summary(rows), dict(value=[1, 3, 9], missing=None))

    def test_reject_invalid_ready(self):
        for event, address in [("ready", "127.0.0.1:0"), ("ready", "0.0.0.0:1234"),
                               ("ready", "127.0.0.1:65536"), ("error", "127.0.0.1:123")]:
            with self.assertRaises(ValueError):
                perf.validate(json.dumps(dict(event=event, listen=address)))

    def test_bad_start_is_reaped(self):
        with tempfile.TemporaryDirectory(dir=os.environ["TMP"]) as tmp:
            child = subprocess.Popen([sys.executable, "-B", "-c",
                                      "import time; print('{}', flush=True); time.sleep(30)"],
                                     stdout=subprocess.PIPE)
            with patch.object(subprocess, "Popen", return_value=child), self.assertRaises(ValueError):
                with perf.server(Path("unused"), Path(tmp)):
                    self.fail("Accepted invalid readiness")
            self.assertIsNotNone(child.poll())

    def test_measurement_timeout_reaps_ready_child(self):
        ready = json.dumps(dict(event="ready", listen="127.0.0.1:9182"))
        with tempfile.TemporaryDirectory(dir=os.environ["TMP"]) as tmp:
            code = f"import time; print({ready!r}, flush=True); time.sleep(30)"
            with subprocess.Popen([sys.executable, "-B", "-c", code],
                                  stdout=subprocess.PIPE) as child:
                try:
                    with patch.object(subprocess, "Popen", return_value=child):
                        with self.assertRaises(TimeoutError):
                            with perf.server(Path("unused"), Path(tmp), timeout=0.1):
                                time.sleep(0.5)
                    self.assertIsNotNone(child.returncode)
                finally:
                    if child.poll() is None:
                        child.kill()
        self.assertFalse(Path(tmp).exists())
