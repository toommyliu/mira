import os
import plistlib
import select
import shutil
import signal
import subprocess
import tempfile
import unittest
from pathlib import Path
from zipfile import ZipFile


SCRIPTS = Path(__file__).resolve().parent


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
        for notice in ["THIRD_PARTY_LICENSES.md", "LICENSE"]:
            Path(notice).touch()
        Path("skua/vendor/Skua").mkdir(parents=True)
        Path("skua/vendor/Skua/COMMIT").write_text("fixture")
        Path("skua/runner-notice.txt").write_text("Skua {skua}")
        Path("scripts").mkdir()
        for script in ["build-app", "bundle-app", "run-dev", "build-skua", "package-app", "package_mira.py"]:
            shutil.copy(SCRIPTS / script, "scripts")
        for profile in ["debug", "release"]:
            directory = Path("target") / profile
            directory.mkdir(parents=True)
            self.command(directory / "mira", 'test "$*" = arg')
        self.command("bin/cargo", 'if [ "$1" = pkgid ]; then echo "mira@$CARGO_PKG_VERSION"; fi')
        self.command("bin/xcrun", "exit 0")
        self.command("bin/git", "exit 1")
        self.command("bin/login", "touch probed; exit 1")
        self.command("bin/swift", "exit 0")
        self.command("bin/codesign", 'test -x "${5:-$4}/Contents/Resources/skua/Mira.Skua"')
        self.command("bin/uvx", '''
            while [ "$1" != Mira ]; do
                case $1 in app=*) app=${1#app=} ;; esac
                shift
            done
            ditto -c -k --norsrc --keepParent "$app" "$2"
        ''')
        self.command("bin/dotnet", '''
            echo "$@" >> dotnet.log
            test "$1" = publish
            while [ "$#" -gt 0 ]; do
                case $1 in
                    --artifacts-path) build=$2 ;;
                    -o) runner=$2 ;;
                    -p:MiraVersion=*) test "${1#*=}" = "$CARGO_PKG_VERSION" ;;
                esac
                shift
            done
            mkdir -p "$runner/notices" "$build/obj/Mira.Skua"
            echo "${LABEL:-local}" > "$runner/Mira.Skua"
            chmod +x "$runner/Mira.Skua"
            touch "$runner/Mira.Skua.dll" "$runner/createdump"
            echo '{}' > "$build/obj/Mira.Skua/project.assets.json"
            echo '{"libraries":{}}' > "$runner/Mira.Skua.deps.json"
        ''')
        self.command("scripts/smoke-skua", r'''
            test -x "$1/Mira.Skua"
            printf '{"name":"Mira.Skua","build":"%s+%040d","rid":"osx-arm64","protocol":1,"runtime":"10.0.16"}' \
                "${VERSION:-$CARGO_PKG_VERSION}" 1
        ''')

    def command(self, path, script):
        path = Path(path)
        path.write_text("#!/bin/sh\nset -eu\n" + script + "\n")
        path.chmod(0o755)

    def test_development_uses_only_explicit_local_builds(self):
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        local = Path("target/Resources/skua")
        bundle = Path("target/Mira.app/Contents/Resources/skua")
        link = Path("target/debug/Mira (Dev).app/Contents/Resources/skua")
        link.mkdir(parents=True)
        (link / "Mira.Skua.dll").touch()
        subprocess.run(dev, env=self.env, check=True)
        subprocess.run(["scripts/build-app"], env=self.env, check=True)
        self.assertFalse(link.exists())
        self.assertFalse(bundle.exists())
        self.assertFalse(Path("dotnet.log").exists())
        self.assertFalse(Path("probed").exists())

        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        subprocess.run(dev, env=self.env, check=True)
        subprocess.run(["scripts/build-app"], env=self.env, check=True)
        self.assertTrue(link.samefile(local))
        self.assertEqual((bundle / "Mira.Skua").read_text(), "local\n")
        self.assertEqual(len(Path("dotnet.log").read_text().splitlines()), 1)
        self.assertFalse(Path("probed").exists())

    def test_copied_dev_app_uses_its_own_worktree_runner(self):
        subprocess.run(["scripts/run-dev", "target/debug/mira", "arg"], env=self.env, check=True)
        shutil.copytree("target/debug", "other/target/debug", symlinks=True)
        link = Path("other/target/debug/Mira (Dev).app/Contents/Resources/skua")
        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        self.assertFalse(link.exists())

        local = Path("other/target/Resources/skua")
        subprocess.run(["scripts/build-skua", local], env=self.env, check=True)
        self.assertTrue(link.samefile(local))

    def test_preview_is_a_distinct_app_and_only_installed_mira_handles_links(self):
        for version, identifier in [
            ("0.6.0", "com.mira.app"),
            ("0.6.0-nightly.20261211.123", "com.mira.app"),
            ("0.6.0-preview.422.1.421", "com.mira.app.preview"),
        ]:
            app = Path("target") / version / "Mira.app"
            subprocess.run(["scripts/bundle-app", "target/release/mira", app, version], env=self.env, check=True)
            info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
            self.assertEqual(info["CFBundleIdentifier"], identifier)
            if identifier == "com.mira.app":
                self.assertEqual(info["CFBundleURLTypes"][0]["CFBundleURLSchemes"], ["mira"])
            else:
                self.assertEqual(info["CFBundleName"], "Mira Preview")
                self.assertNotIn("CFBundleURLTypes", info)

    def test_packages_embed_a_fresh_runner_for_both_channels(self):
        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        for version in ["0.6.0", "0.6.0-nightly.20261211.123"]:
            env = dict(self.env, CARGO_PKG_VERSION=version, LABEL=version)
            subprocess.run(["scripts/package-app"], env=env, check=True)
            out = Path("target/releases") / version
            self.assertEqual({p.name for p in out.iterdir()}, {"Mira.zip", "Mira.dmg"})
            for filename in ["Mira.zip", "Mira.dmg"]:
                with ZipFile(out / filename) as bundle:
                    folder = "Mira.app/Contents/Resources/skua/"
                    self.assertEqual(bundle.read(folder + "Mira.Skua").decode().strip(), version)
                    self.assertTrue(bundle.getinfo(folder + "Mira.Skua").external_attr >> 16 & 0o111)
                    self.assertEqual(bundle.read(folder + "notices/README.txt"), b"Skua fixture")
        self.assertEqual(Path("target/Resources/skua/Mira.Skua").read_text(), "local\n")

    def test_preview_package_only_contains_the_temporary_app_archive(self):
        version = "0.6.0-preview.422.1.421"
        env = dict(self.env, CARGO_PKG_VERSION=version, LABEL=version)
        subprocess.run(["scripts/package-app"], env=env, check=True)
        out = Path("target/releases") / version
        self.assertEqual([p.name for p in out.iterdir()], ["Mira.zip"])
        with ZipFile(out / "Mira.zip") as bundle:
            info = plistlib.loads(bundle.read("Mira.app/Contents/Info.plist"))
            self.assertEqual(info["MiraReleaseVersion"], version)
            self.assertEqual(info["CFBundleIdentifier"], "com.mira.app.preview")

    def test_successful_build_steps_cannot_leave_writers_in_the_package(self):
        with Path("bin/uvx").open("a") as mock:
            mock.write('(sleep 0.5; printf late >&3) 3>>"$2" &\n')
        with Path("scripts/smoke-skua").open("a") as mock:
            mock.write('(sleep 0.5; printf late) &\n')
        subprocess.run(["scripts/package-app"], env=self.env, check=True, stdout=subprocess.PIPE, timeout=30)
        out = Path("target/releases") / self.env["CARGO_PKG_VERSION"]
        self.assertFalse((out / "Mira.dmg").read_bytes().endswith(b"late"))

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

        invalid = dict(env, VERSION="0.6.0-nightly.20261211.123")
        self.assertNotEqual(subprocess.run(["scripts/package-app"], env=invalid).returncode, 0)
        self.assertEqual(previous, {p.name: p.read_bytes() for p in out.iterdir()})
        subprocess.run(["scripts/package-app"], env=env, check=True)
        self.assertNotEqual((out / "Mira.zip").read_bytes(), previous["Mira.zip"])
        self.assertEqual(list(out.parent.iterdir()), [out])


if __name__ == "__main__":
    unittest.main()
