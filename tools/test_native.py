"""Read-only tests of the manual matrix boundaries."""

import os
from pathlib import Path
import plistlib
import tempfile
import unittest
from unittest.mock import patch

from tools import bootstrap, native, native_managers as managers


class NativeTests(unittest.TestCase):
    def test_tag_scratch_has_no_registration(self):
        env = dict(GITHUB_ACTIONS="true", RUNNER_ENVIRONMENT="github-hosted",
                   GITHUB_REPOSITORY="yiwocode/yiwocode", GITHUB_REF="refs/tags/v0.1.0-rc.2",
                   GITHUB_EVENT_NAME="push", TAGGED_OFFLINE="enabled")
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp, \
                patch.dict(os.environ, env, clear=True), patch.object(managers, "powershell") as run:
            managers.private_windows(Path(tmp))
            self.assertEqual(run.call_count, 2)
            with self.assertRaises(ValueError):
                managers.hosted()
            for bad in (bootstrap.BUILD, Path(tmp) / "..", bootstrap.ROOT):
                with self.assertRaises(ValueError):
                    managers.private_windows(bad)
            for key in env:
                with patch.dict(os.environ, {key: "wrong"}), self.assertRaises(ValueError):
                    managers.private_windows(Path(tmp))
            self.assertEqual(run.call_count, 2)

    def test_no_local_registration(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(managers, "run") as run:
            with self.assertRaises(ValueError):
                with managers.register(Path("test"), Path("data"), None):
                    self.fail()
            run.assert_not_called()

    def test_platform_paths(self):
        args = ["/test 路径/bin", "--data-dir", "/test 路径/data", "--listen", "127.0.0.1:0"]
        self.assertIn('ExecStart="/test 路径/bin" "--data-dir" "/test 路径/data"', managers.unit(args))
        self.assertEqual(plistlib.loads(managers.agent("label", args))["ProgramArguments"], args)
        for value in ('line\nbreak', 'a"b', '%h', '$FOO', 'a\\b'):
            with self.assertRaises(ValueError):
                managers.unit([value])

    def test_cleanup_on_error(self):
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as directory:
            path = Path(directory) / "unit"
            with self.assertRaises(RuntimeError):
                with managers.temporary_file(path, b"fixture"):
                    self.assertEqual(path.read_bytes(), b"fixture")
                    raise RuntimeError()
            self.assertFalse(path.exists())
            path.write_bytes(b"existing")
            with self.assertRaises(FileExistsError):
                with managers.temporary_file(path, b"fixture"):
                    self.fail()
            self.assertEqual(path.read_bytes(), b"existing")

    def test_negative_control(self):
        with self.assertRaises(RuntimeError):
            native.reject(lambda: None)
        native.reject(lambda: int("invalid"))

    @unittest.skipUnless(os.name == "posix", "Unix account")
    def test_manager_cleanup(self):
        from unittest.mock import Mock
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as directory, \
                patch.object(Path, "home", return_value=Path(directory)), \
                patch.object(managers, "run") as run:
            run.side_effect = lambda *args, **kwargs: b"yes" if "show-user" in args else b""
            for handler, action in ((managers.linux, "disable"), (managers.mac, "bootout")):
                with self.assertRaisesRegex(RuntimeError, "fixture"):
                    with handler("test", ["/test"], Mock()):
                        raise RuntimeError("fixture")
                self.assertTrue(any(action in call.args for call in run.call_args_list))
                self.assertFalse(any(p.is_file() for p in Path(directory).rglob("*")))
                if handler == managers.linux:
                    self.assertIn("disable-linger", run.call_args.args)
                run.reset_mock()

    def test_task_cleanup(self):
        from unittest.mock import Mock
        with patch.object(managers, "powershell") as run:
            with self.assertRaisesRegex(RuntimeError, "fixture"):
                with managers.windows("test", ["server.exe", "--data-dir", "A 用户"], Mock()):
                    raise RuntimeError("fixture")
            self.assertEqual(run.call_args.kwargs["TEST_ARGS"], '--data-dir "A 用户"')
            self.assertIn("Unregister-ScheduledTask", run.call_args.args[0])

    @unittest.skipUnless(os.name == "posix", "Unix account")
    def test_partial_registration(self):
        from unittest.mock import Mock
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as directory, \
                patch.object(Path, "home", return_value=Path(directory)), \
                patch.object(managers, "run") as run:
            def uncertain(*args, **kwargs):
                if "enable-linger" in args or "bootstrap" in args:
                    raise TimeoutError()
                if "print" in args:
                    return b"program = /test\n"
                return b""

            run.side_effect = uncertain
            for handler, action in ((managers.linux, "disable-linger"), (managers.mac, "bootout")):
                with self.assertRaises(TimeoutError):
                    with handler("test", ["/test"], Mock()):
                        self.fail()
                self.assertTrue(any(action in call.args for call in run.call_args_list))

    def test_partial_task_registration(self):
        from unittest.mock import Mock
        with patch.object(managers, "powershell", side_effect=[TimeoutError(), None]) as run:
            with self.assertRaises(TimeoutError):
                with managers.windows("test", ["server.exe", "arg"], Mock()):
                    self.fail()
            self.assertIn("Unregister-ScheduledTask", run.call_args.args[0])

    def test_browser_counts(self):
        self.assertEqual(native.browser_counts(b"  1 skipped\n  92 passed (2m)\n  1 passed (1s)"), (93, 1))
        self.assertEqual(native.browser_counts(b"  1 passed (1s)"), None)

    def test_private_windows_root(self):
        with patch.object(managers, "hosted"), patch.object(managers, "powershell") as run:
            managers.private_windows(Path("sample 用户"))
            self.assertIn("DirectorySecurity]::new()", run.call_args_list[0].args[0])
            self.assertIn("SetOwner($id)", run.call_args_list[0].args[0])
            self.assertIn("GetOwner(", run.call_args.args[0])
            self.assertIn("GetAccessRules", run.call_args.args[0])
            self.assertEqual(run.call_args.kwargs["TEST_DIR"], "sample 用户")

    @unittest.skipUnless(os.name == "posix", "Unix pseudo-terminal")
    def test_terminal_without_fork_callback(self):
        import pty
        import subprocess
        import sys
        from tools import terminal_fixture
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        original = subprocess.Popen

        def checked(*args, **kwargs):
            self.assertNotIn("preexec_fn", kwargs)
            return original(*args, **kwargs)

        code = ("import os,sys; assert os.tcgetpgrp(0)==os.getpgrp(); "
                "os.close(os.open('/dev/tty',os.O_RDWR)); print(os.getpid()); print('ok',file=sys.stderr)")
        with patch.object(subprocess, "Popen", checked):
            with terminal_fixture.spawn([sys.executable, "-I", "-B", "-c", code], env=os.environ.copy(),
                                        stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                out, err = proc.communicate(timeout=5)
                self.assertEqual((proc.returncode, out.strip(), err.strip()),
                                 (0, str(proc.pid).encode(), b"ok"))

    def test_locations_omit_transcripts(self):
        transcript = ('  File "/private/secret/test_terminal.py", line 99, in private\n'
                      '  File "/private/secret/extra.py", line 42, in other\n'
                      '  File "/private/test_browser.py", line 77, in run\n'
                      'ValueError: private details')
        self.assertEqual(native.locations(transcript), ["test_terminal.py:99", "test_browser.py:77"])

    def test_isolated_clients(self):
        with tempfile.TemporaryDirectory(dir=bootstrap.BUILD) as tmp:
            root = Path(tmp)
            with patch.object(bootstrap, "BUILD", root):
                with native.client_workspace(True) as env:
                    home = Path(env["HOME"])
                    self.assertTrue(home.is_relative_to(root))
                    self.assertNotEqual(home, root / "home")
                    self.assertTrue(home.exists())
                self.assertFalse(home.exists())
                self.assertEqual(list(root.iterdir()), [])

    @unittest.skipUnless(os.name == "posix", "Unix controlling terminal")
    def test_terminal_owner_lifetime(self):
        import pty
        import signal
        import subprocess
        import sys
        import termios
        from tools import terminal_fixture as fixture
        for code, stop in (("import os; assert os.tcgetpgrp(0)==os.getpgrp(); print(os.getpid())", False),
                           ("import time; time.sleep(30)", True)):
            master, slave = pty.openpty()
            self.addCleanup(os.close, master)
            self.addCleanup(os.close, slave)
            original = termios.tcgetattr(slave)
            proc = fixture.Observed([sys.executable, "-I", "-B", "-c", code],
                                    env=os.environ.copy(), stdin=slave,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                self.assertNotEqual(proc.pid, proc.owner.pid)
                if stop:
                    proc.terminate()
                out, err = proc.communicate(timeout=5)
                self.assertEqual(proc.returncode, -signal.SIGTERM if stop else 0)
                self.assertEqual((out.strip(), err), (b"" if stop else str(proc.pid).encode(), b""))
                self.assertEqual(proc.communicate(timeout=1), (out, err))
                self.assertIsNone(proc.owner.poll())
                self.assertEqual(termios.tcgetattr(slave), original)
            finally:
                proc.close()
            self.assertEqual(proc.owner.returncode, 0)

    @unittest.skipUnless(os.name == "posix", "Unix controlling terminal")
    def test_terminal_owner_cleanup_after_timeout(self):
        import pty
        import subprocess
        import sys
        from tools import terminal_fixture as fixture
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        command = [sys.executable, "-I", "-B", "-c", "import time; time.sleep(30)"]
        with fixture.Observed(command, env=os.environ.copy(), stdin=slave, stdout=slave, stderr=slave) as proc:
            self.assertEqual(proc.args, command)
            with self.assertRaises(subprocess.TimeoutExpired):
                proc.wait(timeout=0.01)
        self.assertEqual(proc.owner.returncode, 0)

    def test_windows_client_job_recovery(self):
        from tools import windows_clients
        with patch.object(managers, "hosted"), patch.object(managers, "powershell") as run:
            run.side_effect = [TimeoutError(), None]
            with self.assertRaises(TimeoutError):
                with windows_clients.job(Path("C:/test 目录"), "a" * 64):
                    self.fail()
            setup, cleanup = run.call_args_list
            self.assertIn("-RunLevel Limited", setup.args[0])
            self.assertNotIn("-Trigger", setup.args[0])
            self.assertIn("Unregister-ScheduledTask", cleanup.args[0])
            self.assertIn("TEST_ARGS", cleanup.args[0])
            self.assertEqual(setup.kwargs, cleanup.kwargs)
            self.assertIn('"C:/test 目录"'.replace("/", os.sep), setup.kwargs["TEST_ARGS"])

    def test_windows_client_job_local_refusal(self):
        from tools import windows_clients
        with patch.dict(os.environ, {}, clear=True), patch.object(managers, "powershell") as run:
            with self.assertRaises(ValueError):
                with windows_clients.job(Path("test"), "a" * 64):
                    self.fail()
            run.assert_not_called()

    def test_windows_client_report(self):
        from contextlib import contextmanager, redirect_stdout
        import io
        from types import SimpleNamespace
        from tools import install, test_install, windows_clients

        case = test_install.InstallTests("test_repeat_and_remove")
        case.setUpClass()
        self.addCleanup(case.doCleanups)
        case.setUp()
        installed = case.apply()

        @contextmanager
        def job(folder, digest):
            with patch.object(windows_clients, "os", SimpleNamespace(name="nt")):
                windows_clients.worker(folder, digest)
            yield "fixture"

        def suites(server, trust, env):
            self.assertEqual(server, installed / install.PROGRAMS[1])
            self.assertEqual(trust, case.trust)
            self.assertTrue(Path(env["TMP"]).is_dir())
            print("private transcript")
            print("test_scripts exit 0 unittest cases 31 unittest skipped 2")

        summary = io.StringIO()
        with patch.object(managers, "hosted"), patch.object(managers, "powershell"), \
                patch.object(windows_clients, "job", job), patch.object(native, "clients", suites), \
                redirect_stdout(summary):
            windows_clients.run(case.home, case.selection, case.trust)
        self.assertNotIn("private transcript", summary.getvalue())
        self.assertIn("test_scripts exit 0", summary.getvalue())

    @unittest.skipUnless(os.name == "posix", "Unix controlling terminal")
    def test_terminal_drain(self):
        import pty
        import subprocess
        import sys
        import termios
        from tools import terminal_fixture as fixture
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        saved = termios.tcgetattr(slave)
        code = ("import os,sys; print('data'); print('other',file=sys.stderr); "
                "open('/dev/tty','wb').write(b'x'*131072)")
        with fixture.Observed([sys.executable, "-I", "-B", "-c", code],
                              env=os.environ.copy(), stdin=slave,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            received = bytearray()
            fixture.drain(proc, master, received.extend)
            out, err = proc.communicate(timeout=5)
            self.assertEqual((out.strip(), err.strip()), (b"data", b"other"))
            self.assertEqual(proc.returncode, 0)
            self.assertEqual(len(received), 131072)
            self.assertEqual(termios.tcgetattr(slave), saved)

    @unittest.skipUnless(os.name == "posix", "Unix controlling terminal")
    def test_drain_after_pipe_eof(self):
        import pty
        import subprocess
        import sys
        from tools import terminal_fixture as fixture
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        code = ("import os,time; os.close(1); os.close(2); time.sleep(0.05); "
                "open('/dev/tty','wb').write(b'x'*131072)")
        with fixture.Observed([sys.executable, "-I", "-B", "-c", code],
                              env=os.environ.copy(), stdin=slave,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            received = bytearray()
            fixture.drain(proc, master, received.extend)
            self.assertEqual(proc.communicate(timeout=3), (b"", b""))
            self.assertEqual(proc.returncode, 0)
            self.assertEqual(received, b"x" * 131072)

    def test_split_marker(self):
        from tools import terminal_fixture as fixture
        check = fixture.reject_marker(b"secret")
        check(b"normal output s")
        check(b"ec")
        with self.assertRaisesRegex(AssertionError, "Protected output"):
            check(b"ret")
