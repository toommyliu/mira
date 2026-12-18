import hashlib
import json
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


PACKAGE = Path(__file__).resolve().with_name("package_mira.py")


class PackageSkuaTest(unittest.TestCase):
    def setUp(self):
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            self.addCleanup(signal.signal, sig, signal.getsignal(sig))
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(work.name)

    def publish(self, script, interrupt=None, *, failure=SystemExit):
        popen = subprocess.Popen
        reader, writer = os.pipe()
        self.addCleanup(os.close, reader)

        def start(command, **options):
            self.assertEqual(command[:2], ["dotnet", "publish"])
            child = popen(["/bin/sh", "-c", script], stdout=output, **options)
            self.addCleanup(self.stop, child)
            if interrupt:
                os.kill(os.getpid(), interrupt)
            return child

        with os.fdopen(writer, "wb") as output, patch.object(subprocess, "Popen", start):
            with patch.object(sys, "argv", [PACKAGE, "1.0.0", "target/Resources/skua"]), self.assertRaises(failure) as result:
                runpy.run_path(str(PACKAGE), run_name="__main__")

        # Both the publisher and its compiler hold the write end until they exit.
        self.assertTrue(select.select([reader], [], [], 1)[0], "publisher group survived")
        self.assertEqual(os.read(reader, 1), b"")
        self.assertEqual(list(Path("target/Resources").iterdir()), [])
        if isinstance(result.exception, SystemExit):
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

    def test_interrupt_during_directory_cleanup_preserves_an_earlier_failure(self):
        remove = shutil.rmtree

        def interrupt_cleanup(path, *args, **kwargs):
            os.kill(os.getpid(), signal.SIGINT)
            return remove(path, *args, **kwargs)

        with patch.object(shutil, "rmtree", interrupt_cleanup):
            self.assertEqual(self.publish("exit 42"), 42)
            self.assertEqual(self.publish("exec sleep 10", signal.SIGTERM), 128 + signal.SIGTERM)
            with self.assertRaises(SystemExit) as result:
                self.package()
            self.assertEqual(result.exception.code, 128 + signal.SIGINT)
        self.assertFalse(list(Path("target/Resources").glob(".build-*")))

    def test_interrupt_before_group_termination_does_not_leave_a_compiler_running(self):
        terminate = os.killpg

        def interrupt_termination(group, sig):
            os.kill(os.getpid(), signal.SIGINT)
            terminate(group, sig)

        with patch.object(os, "killpg", interrupt_termination):
            self.assertEqual(self.publish("sleep 10 & exit 42"), 128 + signal.SIGINT)
            self.assertEqual(self.publish("exec sleep 10", signal.SIGTERM), 128 + signal.SIGTERM)

    def test_publisher_failed_with_compiler_running(self):
        self.assertEqual(self.publish("sleep 10 & exit 42"), 42)

    def test_publisher_reported_success_without_finishing(self):
        self.publish("sleep 10 & exit 0", failure=FileNotFoundError)

    def package(self):
        Path("LICENSE").touch()
        Path("skua/vendor/Skua").mkdir(parents=True, exist_ok=True)
        Path("skua/vendor/Skua/COMMIT").write_text("fixture")
        shutil.copy(PACKAGE.parent.parent / "skua/runner-notice.txt", "skua")
        archive = b"private runtime"
        Path("skua/runtime.json").write_text(json.dumps({
            "version": "10.0.16", "size": len(archive), "sha512": hashlib.sha512(archive).hexdigest(),
        }))
        Path("target").mkdir(exist_ok=True)
        Path("target/dotnet-runtime-10.0.16-osx-arm64.tar.gz").write_bytes(archive)
        popen = subprocess.Popen

        def start(command, **options):
            if command[:2] == ["dotnet", "publish"]:
                runner = command[command.index("-o") + 1]
                (runner / "notices").mkdir(parents=True)
                (runner / "Mira.Skua.dll").touch()
                (runner / "Mira.Skua.deps.json").write_text('{"libraries":{}}')
                project = command[command.index("--artifacts-path") + 1] / "obj/Mira.Skua"
                project.mkdir(parents=True)
                (project / "project.assets.json").write_text("{}")
                return popen(["/usr/bin/true"], **options)
            value = '{"build":"1.0.0"}'
            return popen(["/bin/echo", value], **options)

        with patch.object(subprocess, "Popen", start), patch.object(sys, "argv", [PACKAGE, "1.0.0", "target/Resources/skua"]):
            runpy.run_path(str(PACKAGE), run_name="__main__")

    def test_interrupt_on_publication_never_exposes_a_partial_package(self):
        replace = Path.rename

        def interrupt_after_rename(source, target):
            replace(source, target)
            os.kill(os.getpid(), signal.SIGINT)

        with patch.object(Path, "rename", interrupt_after_rename), self.assertRaises(SystemExit) as result:
            self.package()
        self.assertEqual(result.exception.code, 130)
        destination, = Path("target/Resources").iterdir()
        self.assertTrue((destination / "Mira.Skua.dll").is_file())
        self.assertIn("fixture", (destination / "notices/README.txt").read_text())
        (destination / "old.dll").touch()
        self.package()
        self.assertFalse((destination / "old.dll").exists())
        self.assertEqual(list(destination.parent.iterdir()), [destination])

    def test_unrelated_output_is_preserved(self):
        destination = Path("target/Resources/skua")
        destination.mkdir(parents=True)
        metadata = destination / "other.txt"
        metadata.write_text("unrelated")
        with self.assertRaises(SystemExit) as result:
            self.package()
        self.assertNotEqual(result.exception.code, 0)
        self.assertEqual(metadata.read_text(), "unrelated")


if __name__ == "__main__":
    unittest.main()
