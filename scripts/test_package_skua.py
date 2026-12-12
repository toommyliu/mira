import os
import runpy
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import unittest
from contextlib import suppress
from pathlib import Path
from unittest.mock import patch


PACKAGE = Path(__file__).resolve().with_name("package-skua.py")


class PackageSkuaTest(unittest.TestCase):
    def setUp(self):
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            self.addCleanup(signal.signal, sig, signal.getsignal(sig))
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(work.name)

    def publish(self, script, interrupt=None):
        popen = subprocess.Popen
        reader, writer = os.pipe()
        self.addCleanup(os.close, reader)

        def start(command, **options):
            if command == ["dotnet", "--version"]:
                return popen(["/bin/echo", "10.0.404"], **options)
            self.assertEqual(command[:2], ["dotnet", "publish"])
            child = popen(["/bin/sh", "-c", script], stdout=output, **options)
            self.addCleanup(self.stop, child)
            if interrupt:
                os.kill(os.getpid(), interrupt)
            return child

        with os.fdopen(writer, "wb") as output, patch.object(subprocess, "Popen", start):
            with patch.object(sys, "argv", [PACKAGE, "1.0.0"]), self.assertRaises(SystemExit) as result:
                runpy.run_path(str(PACKAGE), run_name="__main__")

        # Both the publisher and its compiler hold the write end until they exit.
        self.assertTrue(select.select([reader], [], [], 1)[0], "publisher group survived")
        self.assertEqual(os.read(reader, 1), b"")
        self.assertEqual(list(Path("target/skua-runner").iterdir()), [])
        return result.exception.code

    def stop(self, child):
        with suppress(ProcessLookupError):
            os.killpg(child.pid, signal.SIGKILL)
        child.wait(timeout=5)

    def test_interrupt_during_spawn(self):
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            with self.subTest(signal=sig):
                self.assertEqual(self.publish("exec sleep 10", sig), 128 + sig)

    def test_publisher_killed_with_compiler_running(self):
        self.assertEqual(self.publish("sleep 10 & kill -TERM $$"), 128 + signal.SIGTERM)

    def test_second_interrupt_during_cleanup_preserves_the_first_exit_code(self):
        remove = shutil.rmtree

        def interrupt_cleanup(path, *args, **kwargs):
            os.kill(os.getpid(), signal.SIGINT)
            return remove(path, *args, **kwargs)

        with patch.object(shutil, "rmtree", interrupt_cleanup):
            self.assertEqual(self.publish("exec sleep 10", signal.SIGTERM), 128 + signal.SIGTERM)

    def test_publisher_failed_with_compiler_running(self):
        self.assertEqual(self.publish("sleep 10 & exit 42"), 42)


if __name__ == "__main__":
    unittest.main()
