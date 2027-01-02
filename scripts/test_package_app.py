import hashlib
import json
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
ASSEMBLY = "Mira.Skua.app/Contents/Resources/Mira.Skua.dll"


class PackageAppTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory(prefix="Mira build ")
        self.addCleanup(work.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(work.name)
        self.env = dict(
            PATH=f"{work.name}/bin:/usr/bin:/bin", HOME=work.name,
            MIRA_LICENSE_DIR=work.name, CARGO_PKG_VERSION="0.6.0", TMPDIR=work.name,
        )
        Path("bin").mkdir()
        for notice in ["THIRD_PARTY_LICENSES.md", "LICENSE"]:
            Path(notice).touch()
        Path("skua").mkdir()
        archive = b"private runtime"
        self.runtime = "dotnet-runtime-10.0.16-osx-arm64.tar.gz"
        Path("skua/runtime.json").write_text(json.dumps({
            "version": "10.0.16", "size": len(archive), "sha512": hashlib.sha512(archive).hexdigest(),
        }))
        Path("target").mkdir()
        (Path("target") / self.runtime).write_bytes(archive)
        Path("skua/runner-notice.txt").write_text("Skua fixture")
        Path("scripts").mkdir()
        for script in ["build-app", "bundle-app", "run-dev", "build-skua", "compatible-skua", "package-app", "package_mira.py"]:
            shutil.copy(SCRIPTS / script, "scripts")
        for profile in ["debug", "release"]:
            directory = Path("target") / profile
            directory.mkdir(parents=True)
            self.command(directory / "mira", 'test "$*" = arg')
        self.command("bin/cargo", 'if [ "$1" = pkgid ]; then echo "mira@$CARGO_PKG_VERSION"; fi')
        Path("assets/MiraDev.icon").mkdir(parents=True)
        self.command("bin/xcrun", '''
            output=$4
            while [ "$1" != --app-icon ]; do shift; done
            echo "$2" > "$output/Assets.car"
            echo "$2" > "$output/$2.icns"
        ''')
        Path("script-packages").mkdir()
        Path("script-packages/example.ts").write_text("bundled")
        self.command("bin/git", 'test "$1" = archive; tar -cf "$3" "$5"')
        self.command("bin/swift", "exit 0")
        self.command("bin/node", 'test "$1" = scripts/licenses.ts; echo generated > "$2"')
        self.command("scripts/bundle-sparkle", '''
            echo "Sparkle license" > "$1/LICENSE"
            touch "$1/Mira.app/Contents/MacOS/BinaryDelta"
            chmod +x "$1/Mira.app/Contents/MacOS/BinaryDelta"
        ''')
        self.command("bin/codesign", '''
            case "${5:-$4}" in
                */Mira.Skua.app) test -x "$4/Contents/MacOS/Mira.Skua" ;;
                *) test -f "${5:-$4}/Contents/Resources/skua/Mira.Skua.app/Contents/Resources/Mira.Skua.dll" ;;
            esac
        ''')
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
            case "$*" in *"--self-contained false"*) ;; *) exit 1 ;; esac
            while [ "$#" -gt 0 ]; do
                case $1 in
                    --artifacts-path) build=$2 ;;
                    -o) runner=$2 ;;
                    -p:MiraVersion=*) test "${1#*=}" = "$CARGO_PKG_VERSION" ;;
                esac
                shift
            done
            mkdir -p "$runner" "$build/obj/Mira.Skua"
            echo helper > "$runner/Mira.Skua"
            chmod +x "$runner/Mira.Skua"
            echo "${LABEL:-local}" > "$runner/Mira.Skua.dll"
            echo '{}' > "$build/obj/Mira.Skua/project.assets.json"
            printf '{"libraries":{"Mira.Skua/%s":{"type":"project"}}}' "$CARGO_PKG_VERSION" > "$runner/Mira.Skua.deps.json"
        ''')
        self.command("scripts/smoke-skua", r'''
            test -f "$1/Mira.Skua.app/Contents/Resources/Mira.Skua.dll"
            test "$(cat "$2")" = "private runtime"
            printf '{"name":"Mira.Skua","build":"%s+%040d","rid":"osx-arm64","protocol":1,"runtime":"10.0.16"}' \
                "${VERSION:-$CARGO_PKG_VERSION}" 1
        ''')

    def command(self, path, script):
        path = Path(path)
        path.write_text("#!/bin/sh\nset -eu\n" + script + "\n")
        path.chmod(0o755)

    def install_skua(self):
        scripts = Path(".mira/profiles/default/files/skua/Scripts")
        scripts.mkdir(parents=True)
        (scripts / ".mira-install.json").touch()

    def test_dev_runner_checks_the_installed_skua_receipt_only_for_release(self):
        scripts = Path("Mira/skua/Scripts")
        scripts.mkdir(parents=True)
        (scripts / ".mira-install.json").touch()
        subprocess.run(["scripts/run-dev", "target/debug/mira", "arg"], env=self.env, check=True)
        self.assertFalse(Path("dotnet.log").exists())
        subprocess.run(["scripts/run-dev", "target/release/mira", "arg"], env=self.env, check=True)
        host = Path("target/release/Mira (Dev).app/Contents/Resources/skua") / ASSEMBLY
        self.assertEqual(host.read_text(), "local\n")

    def test_development_works_without_a_runner_and_picks_up_a_local_build(self):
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

        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        subprocess.run(dev, env=self.env, check=True)
        subprocess.run(["scripts/build-app"], env=self.env, check=True)
        self.assertEqual((link / ASSEMBLY).read_text(), "local\n")
        self.assertEqual((bundle / ASSEMBLY).read_text(), "local\n")

        bumped = dict(self.env, CARGO_PKG_VERSION="0.7.0")
        subprocess.run(dev, env=bumped, check=True)
        subprocess.run(["scripts/build-app"], env=bumped, check=True)
        self.assertFalse(link.exists())
        self.assertFalse(bundle.exists())
        self.assertEqual(len(Path("dotnet.log").read_text().splitlines()), 1)

    def test_dev_prefers_the_local_runner_then_the_built_app_then_installed_mira(self):
        self.install_skua()
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        host = Path("target/debug/Mira (Dev).app/Contents/Resources/skua") / ASSEMBLY
        Path("Applications").mkdir()
        subprocess.run(["scripts/build-app", "--release"], env=dict(self.env, LABEL="installed"), check=True)
        Path("target/Mira.app").rename("Applications/Mira.app")
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.read_text(), "installed\n")

        subprocess.run(["scripts/build-app", "--release"], env=dict(self.env, LABEL="built"), check=True)
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.read_text(), "built\n")

        Path("target/Mira.app/Contents/Resources/skua/Mira.Skua.app/Contents/MacOS/Mira.Skua").unlink()
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.read_text(), "installed\n")

        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.read_text(), "local\n")
        self.assertEqual(len(Path("dotnet.log").read_text().splitlines()), 3)

    def test_dev_helper_uses_the_parent_icon_without_changing_the_shared_runner(self):
        subprocess.run(["scripts/build-app", "--release"], env=self.env, check=True)
        source = Path("target/Mira.app/Contents/Resources/skua/Mira.Skua.app/Contents")
        local = Path("target/Resources/skua")
        local.parent.mkdir(exist_ok=True)
        local.symlink_to(source.parents[1].resolve())
        original = (source / "Info.plist").read_bytes()
        parent = Path("target/debug/Mira (Dev).app/Contents")
        helper = parent / "Resources/skua/Mira.Skua.app/Contents"
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        subprocess.run(dev, env=self.env, check=True)
        main = plistlib.loads((parent / "Info.plist").read_bytes())
        info = plistlib.loads((helper / "Info.plist").read_bytes())
        self.assertEqual(info["CFBundleIdentifier"], main["CFBundleIdentifier"] + ".skua")
        self.assertEqual(info["CFBundleIconName"], main["CFBundleIconName"])
        self.assertTrue(info["LSBackgroundOnly"])
        for name in ("Assets.car", "MiraDev.icns"):
            self.assertEqual((helper / "Resources" / name).read_bytes(), (parent / "Resources" / name).read_bytes())
        self.assertEqual((source / "Info.plist").read_bytes(), original)
        self.assertEqual((source / "Resources/Assets.car").read_text(), "Mira\n")
        host = helper / "MacOS/Mira.Skua"
        stamp = host.stat()
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.stat().st_ino, stamp.st_ino)
        self.assertEqual(host.stat().st_ctime_ns, stamp.st_ctime_ns)

    def test_dev_builds_once_for_installed_skua_when_mira_versions_differ(self):
        self.install_skua()
        Path("Applications").mkdir()
        installed = dict(self.env, CARGO_PKG_VERSION="0.7.0", LABEL="installed")
        subprocess.run(["scripts/build-app", "--release"], env=installed, check=True)
        Path("target/Mira.app").rename("Applications/Mira.app")
        (Path("target") / self.runtime).unlink()
        self.command("bin/curl", "exit 1")
        Path("target").rename("cached target")
        Path("target").symlink_to("cached target")

        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        host = Path("target/debug/Mira (Dev).app/Contents/Resources/skua") / ASSEMBLY
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.read_text(), "local\n")
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.read_text(), "local\n")
        subprocess.run(dev, env=installed, check=True)
        self.assertEqual(host.read_text(), "installed\n")
        self.assertEqual(len(Path("dotnet.log").read_text().splitlines()), 2)

    def test_dev_still_starts_if_the_skua_build_fails_and_retries_next_launch(self):
        self.install_skua()
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        host = Path("target/debug/Mira (Dev).app/Contents/Resources/skua") / ASSEMBLY
        local = Path("target/Resources/skua")
        local.mkdir(parents=True)
        (local / "Mira.Skua.dll").write_text("stale")
        (local / "runtime.json").write_text("{}")
        self.command("target/debug/mira", "touch started")
        sdk = Path("bin/dotnet")
        sdk.rename("bin/sdk")
        self.command(sdk, "kill -TERM $$")
        subprocess.run(dev, env=self.env, check=True)
        self.assertTrue(Path("started").exists())
        self.assertFalse(host.exists())
        Path("bin/sdk").replace(sdk)
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual(host.read_text(), "local\n")

    def test_interrupting_the_skua_build_cancels_the_dev_launch(self):
        self.install_skua()
        self.command("bin/dotnet", "echo ready; exec sleep 10")
        self.command("target/debug/mira", "touch started")
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        with subprocess.Popen(dev, env=self.env, start_new_session=True, stdout=subprocess.PIPE) as launcher:
            self.assertTrue(select.select([launcher.stdout], [], [], 5)[0])
            self.assertEqual(launcher.stdout.readline(), b"ready\n")
            os.killpg(launcher.pid, signal.SIGINT)
            launcher.communicate(timeout=3)
            self.assertFalse(Path("started").exists())
            self.assertNotEqual(launcher.returncode, 0)

    def test_dev_skips_apps_for_a_different_mira_or_runtime(self):
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        link = Path("target/debug/Mira (Dev).app/Contents/Resources/skua")
        subprocess.run(["scripts/build-app", "--release"], env=self.env, check=True)
        subprocess.run(dev, env=dict(self.env, CARGO_PKG_VERSION="0.7.0"), check=True)
        self.assertFalse(link.exists())

        Path("target/Mira.app/Contents/Resources/skua/runtime.json").write_text("{}")
        subprocess.run(dev, env=self.env, check=True)
        self.assertFalse(link.exists())

    def test_dev_skips_runners_with_incompatible_skua_callbacks(self):
        dev = ["scripts/run-dev", "target/debug/mira", "arg"]
        link = Path("target/debug/Mira (Dev).app/Contents/Resources/skua")
        manifest = Path("skua/runtime.json")
        current = json.loads((SCRIPTS.parent / manifest).read_text())
        legacy = {key: current[key] for key in ("version", "size", "sha512")}
        subprocess.run(["scripts/build-app", "--release"], env=self.env, check=True)
        bundle = Path("target/Mira.app/Contents/Resources/skua")
        (bundle / "runtime.json").write_text(json.dumps(legacy))
        manifest.write_text(json.dumps(current))
        subprocess.run(dev, env=self.env, check=True)
        self.assertFalse(link.exists())

        local = Path("target/Resources/skua")
        shutil.copytree(bundle, local)
        (local / "runtime.json").write_text(json.dumps({**current, "runnerApi": 2}))
        subprocess.run(dev, env=self.env, check=True)
        self.assertFalse(link.exists())
        shutil.copyfile(manifest, bundle / "runtime.json")
        subprocess.run(dev, env=self.env, check=True)
        self.assertEqual((link / ASSEMBLY).read_text(), (bundle / ASSEMBLY).read_text())
        subprocess.run(["scripts/build-app"], env=self.env, check=True)
        self.assertFalse(bundle.exists())

    def test_copied_dev_app_uses_its_own_worktree_runner(self):
        subprocess.run(["scripts/run-dev", "target/debug/mira", "arg"], env=self.env, check=True)
        shutil.copytree("target/debug", "other/target/debug", symlinks=True)
        link = Path("other/target/debug/Mira (Dev).app/Contents/Resources/skua")
        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        self.assertFalse(link.exists())

        local = Path("other/target/Resources/skua")
        subprocess.run(["scripts/build-skua", local], env=self.env, check=True)
        self.assertTrue(link.samefile(local))

    def test_release_build_restores_a_pruned_target_without_replacing_the_link(self):
        target = Path("target")
        target.rename("fixtures")
        cache = Path("cache/build")
        target.symlink_to(cache)
        self.command("bin/curl", f'cp "fixtures/{self.runtime}" "$6"')
        self.command("bin/cargo", '''
            case "$1" in
                build) cp -R fixtures/release target/ ;;
                pkgid) echo "mira@$CARGO_PKG_VERSION" ;;
            esac
        ''')

        subprocess.run(["scripts/build-app", "--release"], env=self.env, check=True)
        self.assertEqual(target.readlink(), cache)
        self.assertEqual((cache / self.runtime).read_bytes(), b"private runtime")
        self.assertTrue((cache / "Mira.app/Contents/MacOS/mira").is_file())

    def test_packages_embed_a_fresh_runner_for_both_channels(self):
        subprocess.run(["scripts/build-skua"], env=self.env, check=True)
        Path("THIRD_PARTY_LICENSES.md").write_text("cached\n")
        for version in ["0.6.0", "0.6.0-nightly.20261211.123"]:
            env = dict(self.env, CARGO_PKG_VERSION=version, LABEL=version)
            if "nightly" not in version:
                del env["MIRA_LICENSE_DIR"]
            subprocess.run(["scripts/package-app"], env=env, check=True)
            out = Path("target/releases") / version
            self.assertEqual({p.name for p in out.iterdir()}, {"Mira.zip", "Mira.dmg", self.runtime})
            self.assertEqual((out / self.runtime).read_bytes(), b"private runtime")
            for filename in ["Mira.zip", "Mira.dmg"]:
                with ZipFile(out / filename) as bundle:
                    self.assertTrue(bundle.getinfo("Mira.app/Contents/MacOS/BinaryDelta").external_attr >> 16 & 0o111)
                    self.assertEqual(bundle.read("Mira.app/Contents/Resources/script-packages/example.ts"), b"bundled")
                    notices = bundle.read("Mira.app/Contents/Resources/THIRD_PARTY_LICENSES.md")
                    self.assertIn(b"cached" if "nightly" in version else b"generated", notices)
                    self.assertEqual(notices.count(b"Sparkle license"), 1)
                    folder = "Mira.app/Contents/Resources/skua/"
                    self.assertEqual(bundle.read(folder + ASSEMBLY).decode().strip(), version)
                    helper = folder + "Mira.Skua.app/Contents/"
                    info = plistlib.loads(bundle.read(helper + "Info.plist"))
                    main = plistlib.loads(bundle.read("Mira.app/Contents/Info.plist"))
                    self.assertTrue(info["LSBackgroundOnly"])
                    self.assertEqual(info["CFBundleIconName"], main["CFBundleIconName"])
                    self.assertNotEqual(info["CFBundleIdentifier"], main["CFBundleIdentifier"])
                    self.assertTrue(bundle.getinfo(helper + "MacOS/" + info["CFBundleExecutable"]).external_attr >> 16 & 0o111)
                    self.assertFalse(any(name.endswith(self.runtime) for name in bundle.namelist()))
                    self.assertEqual(bundle.read(folder + "notices/README.txt"), b"Skua fixture")
        self.assertEqual((Path("target/Resources/skua") / ASSEMBLY).read_text(), "local\n")

    def test_build_stops_when_git_cannot_archive_the_bundled_scripts(self):
        self.command("bin/git", "exit 1")
        self.assertNotEqual(subprocess.run(["scripts/build-app"], env=self.env).returncode, 0)
        self.assertFalse(Path("target/Mira.app").exists())

    def test_build_recovers_from_a_bad_cache_and_rejects_unverified_downloads(self):
        cached = Path("target") / self.runtime
        cached.write_bytes(b"damaged runtime")
        self.command("bin/curl", '''
            echo "$4" >> downloads
            case "$4" in
                https://github.com/*) printf 'garbled runtime' > "$6" ;;
                https://builds.dotnet.microsoft.com/*) printf '%s' "$RUNTIME" > "$6" ;;
                *) exit 1 ;;
            esac
        ''')
        def build(runtime):
            return subprocess.run(["scripts/build-skua"], env=dict(self.env, RUNTIME=runtime))

        self.assertNotEqual(build("another runtime").returncode, 0)
        self.assertFalse(Path("target/Resources/skua").exists())
        self.assertEqual(build("private runtime").returncode, 0)
        self.assertEqual(cached.read_bytes(), b"private runtime")
        self.assertEqual(build("unavailable").returncode, 0)
        self.assertEqual(len(Path("downloads").read_text().splitlines()), 4)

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
