import hashlib
import json
import os
import select
import shutil
import signal
import subprocess
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile


SCRIPTS = Path(__file__).resolve().parent
ASSET = "Mira.Skua-osx-arm64.zip"


class PackageAppTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory(prefix="Mira build ")
        self.addCleanup(work.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(work.name)
        self.env = dict(
            PATH=f"{work.name}/bin:/usr/bin:/bin", HOME=work.name, SHELL=f"{work.name}/bin/login",
            MIRA_LICENSE_DIR=work.name, CARGO_PKG_VERSION="0.6.0", TMPDIR=work.name,
        )
        Path("bin").mkdir()
        Path(".git").mkdir()
        for notice in ["THIRD_PARTY_LICENSES.md", "RUST_STANDARD_LIBRARY_LICENSES.html", "LICENSE"]:
            Path(notice).touch()
        Path("skua/vendor/Skua").mkdir(parents=True)
        Path("skua/vendor/Skua/COMMIT").write_text("fixture")
        shutil.copy(SCRIPTS.parent / "skua/runner-notice.txt", "skua")
        Path("scripts").mkdir()
        for script in ["build-app", "bundle-app", "run-dev", "build-skua", "package-app", "package_skua.py"]:
            shutil.copy(SCRIPTS / script, "scripts")
        for profile in ["debug", "release"]:
            directory = Path("target") / profile
            directory.mkdir(parents=True)
            self.command(directory / "mira", 'test "$*" = arg')
        self.command("bin/cargo", 'if [ "$1" = pkgid ]; then echo "mira@$CARGO_PKG_VERSION"; fi')
        self.command("bin/xcrun", "exit 0")
        self.command("bin/git", 'test "$1" = rev-parse && printf "%040d\\n" 1')
        self.command("bin/login", "touch probed; exit 1")
        self.command("bin/swift", "exit 0")
        self.command("bin/codesign", 'test -f "$5/Contents/Resources/skua/manifest.json"')
        self.command("bin/uvx", '''
            while [ "$1" != Mira ]; do
                case $1 in app=*) app=${1#app=} ;; esac
                shift
            done
            ditto -c -k --norsrc --keepParent "$app" "$2"
        ''')
        self.command("bin/dotnet", '''
            echo "$@" >> dotnet.log
            if [ "$1" = --version ]; then echo 10.0.404; exit; fi
            test "$1" = publish
            while [ "$#" -gt 0 ]; do
                case $1 in
                    --artifacts-path) build=$2 ;;
                    -o) runner=$2 ;;
                    -p:MiraVersion=*) test "${1#*=}" = "$CARGO_PKG_VERSION" ;;
                esac
                shift
            done
            mkdir -p "$runner"
            echo "${LABEL:-local}" > "$runner/Mira.Skua.dll"
            if [ -n "${build:-}" ]; then
                mkdir -p "$runner/notices" "$build/obj/Mira.Skua"
                echo '{}' > "$build/obj/Mira.Skua/project.assets.json"
                echo '{"libraries":{}}' > "$runner/Mira.Skua.deps.json"
            fi
        ''')
        self.command("scripts/smoke-skua", r'''
            printf '{"name":"Mira.Skua","build":"%s+%040d","rid":"osx-arm64","protocol":1,"runtime":"10.0.16"}' \
                "${VERSION:-$CARGO_PKG_VERSION}" 1
        ''')

    def command(self, path, script):
        path = Path(path)
        path.write_text("#!/bin/sh\nset -eu\n" + script + "\n")
        path.chmod(0o755)

    def test_local_runner_is_explicit_and_replaced_as_a_unit(self):
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        app = ["scripts/build-app", "--release"]
        local = Path("target/Resources/skua")
        bundle = Path("target/Mira.app/Contents")
        development = Path("target/debug/Mira (Dev).app/Contents")
        for command, contents in [(app, bundle), (dev, development)]:
            runner = contents / "Resources/skua"
            runner.mkdir(parents=True)
            (runner / "Mira.Skua.dll").touch()
            (runner / "manifest.json").touch()
            marker = contents / "skua-built"
            marker.touch()
            subprocess.run(command, env=self.env, check=True)
            self.assertFalse(runner.exists())
            self.assertFalse(marker.exists())
        self.assertFalse(Path("dotnet.log").exists())
        self.assertFalse(Path("probed").exists())

        local.mkdir(parents=True)
        (local / "old.dll").touch()
        (local / "manifest.json").touch()
        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        self.assertEqual([p.name for p in local.iterdir()], ["Mira.Skua.dll"])
        subprocess.run(dev, env=self.env, check=True)
        dev_runner = development / "Resources/skua"
        self.assertEqual((dev_runner / "Mira.Skua.dll").read_text(), "local\n")
        app_runner = bundle / "Resources/skua"
        subprocess.run([*app, "--with-skua"], env=self.env, check=True)
        self.assertEqual((app_runner / "Mira.Skua.dll").read_text(), "local\n")
        subprocess.run(app, env=self.env, check=True)
        self.assertFalse(app_runner.exists())
        shutil.rmtree(local)
        subprocess.run(dev, env=self.env, check=True)
        self.assertFalse(os.path.lexists(dev_runner))
        self.assertNotEqual(subprocess.run([*app, "--with-skua"], env=self.env).returncode, 0)
        self.assertEqual(len(Path("dotnet.log").read_text().splitlines()), 1)
        self.assertFalse(Path("probed").exists())

    def test_package_pins_the_verified_build_for_both_channels(self):
        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        for version in ["0.6.0", "0.6.0-nightly.20261211.123"]:
            env = dict(self.env, CARGO_PKG_VERSION=version, LABEL=version)
            subprocess.run(["scripts/package-app"], env=env, check=True)
            out = Path("target/releases") / version
            self.assertEqual({p.name for p in out.iterdir()}, {"Mira.zip", "Mira.dmg", ASSET})
            data = (out / ASSET).read_bytes()
            digest = hashlib.sha256(data).hexdigest()
            runner = Path("target/skua-runner") / digest
            self.assertEqual(data, (runner / ASSET).read_bytes())
            with ZipFile(out / ASSET) as archive:
                self.assertIn(b"Private test build. Do not distribute.", archive.read("notices/README.txt"))
                self.assertEqual(archive.read("Mira.Skua.dll").decode().strip(), version)
            for filename in ["Mira.zip", "Mira.dmg"]:
                with ZipFile(out / filename) as bundle:
                    folder = "Mira.app/Contents/Resources/skua/"
                    files = [name for name in bundle.namelist() if name.startswith(folder) and name != folder]
                    self.assertEqual(files, [folder + "manifest.json"])
                    manifest = bundle.read(files[0])
                    self.assertEqual(manifest, (runner / "manifest.json").read_bytes())
                    info = json.loads(manifest)
                    self.assertEqual(info["build"], f"{version}+{1:040d}")
                    self.assertEqual((info["sha256"], info["bytes"]), (digest, len(data)))

    def test_successful_build_steps_cannot_leave_writers_in_the_published_package(self):
        with Path("bin/uvx").open("a") as mock:
            mock.write('(sleep 0.5; printf late >&3) 3>>"$2" &\n')
        with Path("scripts/smoke-skua").open("a") as mock:
            mock.write('(sleep 0.5; printf late >&3) 3>>"$1" &\n')
        subprocess.run(["scripts/package-app"], env=self.env, check=True, stdout=subprocess.PIPE, timeout=30)
        out = Path("target/releases") / self.env["CARGO_PKG_VERSION"]
        for asset in ["Mira.dmg", ASSET]:
            self.assertFalse((out / asset).read_bytes().endswith(b"late"), asset)

    def test_parent_interrupt_stops_workers_before_cleanup_and_preserves_previous_set(self):
        out = Path("target/releases") / self.env["CARGO_PKG_VERSION"]
        subprocess.run(["scripts/package-app"], env=self.env, check=True)
        previous = {p.name: p.read_bytes() for p in out.iterdir()}
        env = dict(self.env, LABEL="retry")
        for command, sig in [("cargo", signal.SIGINT), ("dotnet", signal.SIGHUP), ("uvx", signal.SIGTERM)]:
            with self.subTest(command=command):
                path = Path("bin") / command
                original = path.read_text()
                self.command(path, '''
                    if [ "$1" = --version ]; then echo 10.0.404; exit; fi
                    trap '' HUP INT TERM
                    (echo ready; sleep 10; touch survived) &
                    wait
                ''')
                with subprocess.Popen(["scripts/package-app"], env=env, stdout=subprocess.PIPE) as parent:
                    try:
                        self.assertTrue(select.select([parent.stdout], [], [], 5)[0])
                        self.assertEqual(parent.stdout.readline(), b"ready\n")
                        parent.send_signal(sig)
                        parent.communicate(timeout=3)
                        self.assertEqual(parent.returncode, 128 + sig)
                    finally:
                        path.write_text(original)
                self.assertFalse(Path("survived").exists())
                self.assertEqual(previous, {p.name: p.read_bytes() for p in out.iterdir()})
                self.assertEqual(list(out.parent.iterdir()), [out])
                self.assertFalse(list(Path("target/skua-runner").glob(".build-*")))

        digest = hashlib.sha256(previous[ASSET]).hexdigest()
        (Path("target/skua-runner") / digest / ASSET).write_bytes(bytes(len(previous[ASSET])))
        self.assertNotEqual(subprocess.run(["scripts/package-app"], env=self.env).returncode, 0)
        self.assertEqual(previous, {p.name: p.read_bytes() for p in out.iterdir()})

        invalid = dict(env, VERSION="0.6.0-nightly.20261211.123")
        self.assertNotEqual(subprocess.run(["scripts/package-app"], env=invalid).returncode, 0)
        self.assertEqual(previous, {p.name: p.read_bytes() for p in out.iterdir()})
        subprocess.run(["scripts/package-app"], env=env, check=True)
        self.assertNotEqual((out / ASSET).read_bytes(), previous[ASSET])
        self.assertEqual(list(out.parent.iterdir()), [out])


if __name__ == "__main__":
    unittest.main()
