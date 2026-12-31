import ctypes
import errno
import hashlib
import json
import os
import plistlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager, suppress
from pathlib import Path


cancelled = None
interruptible = False


def interrupt(signum, frame):
    global cancelled
    if cancelled is None:
        cancelled = 128 + signum
        if interruptible:
            raise SystemExit(cancelled)


def allow_interrupts():
    global interruptible
    interruptible = True
    if cancelled is not None:
        raise SystemExit(cancelled)


def run(command, *, check=True, **options):
    global interruptible
    # Popen can be interrupted after fork, before it returns the child's process group.
    interruptible = False
    with subprocess.Popen(command, start_new_session=True, **options) as child:
        try:
            allow_interrupts()
            child.wait()
        finally:
            interruptible = False
            # A successful build step can leave workers writing to the staged files.
            # macOS can report EPERM when the group contains only zombies.
            with suppress(ProcessLookupError, PermissionError):
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
                # A fork in progress can join the group after the first signal.
                while True:
                    os.killpg(child.pid, signal.SIGKILL)
                    time.sleep(0.01)
    allow_interrupts()
    if check and child.returncode:
        raise SystemExit(128 - child.returncode if child.returncode < 0 else child.returncode)
    return subprocess.CompletedProcess(command, child.returncode)


def capture(command, **options):
    # Waiting for EOF on a pipe would let a descendant hold the build open.
    with tempfile.TemporaryFile() as output:
        run(command, stdout=output, **options)
        output.seek(0)
        return output.read().decode()


@contextmanager
def workspace(output):
    global interruptible
    interruptible = False
    # Cargo cache managers can prune the directory behind the target symlink.
    output.resolve().mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output, prefix=".build-") as directory:
        try:
            allow_interrupts()
            yield Path(directory)
        finally:
            interruptible = False
    allow_interrupts()


def publish(staged, out):
    try:
        staged.rename(out)
    except OSError as error:
        if error.errno not in (errno.EEXIST, errno.ENOTEMPTY):
            raise
        # macOS can atomically exchange two nonempty directories.
        rename_swap = 0x00000002
        if ctypes.CDLL(None, use_errno=True).renamex_np(os.fsencode(staged), os.fsencode(out), rename_swap):
            code = ctypes.get_errno()
            raise OSError(code, os.strerror(code), out)


def runtime_archive(root=Path(".")):
    pin = json.loads((root / "skua/runtime.json").read_text())
    version = pin["version"]
    name = f"dotnet-runtime-{version}-osx-arm64.tar.gz"
    archive = root / "target" / name

    def verified(path):
        return (path.is_file() and path.stat().st_size == pin["size"]
                and hashlib.sha512(path.read_bytes()).hexdigest() == pin["sha512"])

    if not verified(archive):
        with workspace(archive.parent) as work:
            download = work / name
            for url in [
                f"https://github.com/toommyliu/mira/releases/latest/download/{name}",
                f"https://builds.dotnet.microsoft.com/dotnet/Runtime/{version}/{name}",
            ]:
                result = run(["curl", "-fsSL", "--retry", "2", url, "-o", download], check=False)
                if result.returncode == 0 and verified(download):
                    download.replace(archive)
                    break
            else:
                sys.exit(f"Couldn't download and verify {name}.")
    return archive


SKUA_CONTENTS = Path("Mira.Skua.app/Contents")


def build_runner(work, version):
    runner = work / "runner"
    published = runner / SKUA_CONTENTS / "Resources"
    # Killed SDK processes cannot remove their diagnostic sockets and pipes.
    env = {**os.environ, "DOTNET_EnableDiagnostics": "0", "TMPDIR": str(work.resolve())}
    run([
        "dotnet", "publish", "skua/Host/Mira.Skua.csproj", "-c", "Release",
        "--self-contained", "false", "--disable-build-servers",
        "--artifacts-path", work / "build", "-o", published,
        "-p:DebugType=None", f"-p:MiraVersion={version}", "-nologo", "-v", "q",
    ], env=env)

    shutil.copyfile("skua/runtime.json", runner / "runtime.json")
    notices = runner / "notices"
    notices.mkdir(exist_ok=True)
    assets = json.loads((work / "build/obj/Mira.Skua/project.assets.json").read_text())
    libraries = json.loads((published / "Mira.Skua.deps.json").read_text())["libraries"]
    licenses = {
        "CommunityToolkit.Mvvm": ["License.md", "ThirdPartyNotices.txt"],
        "Microsoft.CodeAnalysis.Common": ["ThirdPartyNotices.rtf"],
        "Microsoft.CodeAnalysis.CSharp": ["ThirdPartyNotices.rtf"],
        "Newtonsoft.Json": ["LICENSE.md"],
    }
    for library, details in libraries.items():
        if details["type"] != "package":
            continue
        name = library.split("/")[0]
        if name not in licenses:
            sys.exit(f"Review the notices for {library} before packaging.")
        candidates = (Path(root) / details["path"] for root in assets["packageFolders"])
        package = next(path for path in candidates if path.is_dir())
        destination = notices / name
        destination.mkdir()
        for filename in licenses[name]:
            shutil.copyfile(package / filename, destination / filename)

    shutil.copyfile("LICENSE", notices / "Mira.txt")
    shutil.copyfile("skua/runner-notice.txt", notices / "README.txt")

    run(["scripts/bundle-app", "--skua", published / "Mira.Skua", runner / "Mira.Skua.app", version])
    return runner


def dev_runner(source, resources):
    parent = plistlib.loads((resources.parent / "Info.plist").read_bytes())
    output = resources / "skua"
    icon = parent["CFBundleIconFile"]
    assets = [file for file in (resources / "Assets.car", resources / f"{icon}.icns") if file.is_file()]
    # Replacing an unchanged helper invalidates Mira's compiled script cache.
    stamps = []
    for file in [source / SKUA_CONTENTS / "MacOS/Mira.Skua", Path(__file__), *assets]:
        stat = file.stat()
        stamps.append((stat.st_dev, stat.st_ino, stat.st_ctime_ns))
    key = json.dumps([parent, stamps], sort_keys=True)
    marker = output / ".dev-source"
    if not output.is_symlink() and marker.is_file() and marker.read_text() == key:
        return
    with workspace(resources) as work:
        runner = work / "skua"
        run(["cp", "-cRH", source, runner])
        contents = runner / SKUA_CONTENTS
        plist = contents / "Info.plist"
        info = plistlib.loads(plist.read_bytes())
        images = contents / "Resources"
        (images / (info["CFBundleIconFile"] + ".icns")).unlink(missing_ok=True)
        (images / "Assets.car").unlink(missing_ok=True)
        for asset in assets:
            shutil.copyfile(asset, images / asset.name)
        info.update(
            CFBundleIdentifier=parent["CFBundleIdentifier"] + ".skua",
            CFBundleName="Mira.Skua (Dev)",
            CFBundleIconName=parent["CFBundleIconName"],
            CFBundleIconFile=icon,
        )
        plist.write_bytes(plistlib.dumps(info))
        run(["codesign", "--force", "--sign", "-", contents.parent])
        (runner / ".dev-source").write_text(key)
        if output.is_symlink():
            output.unlink()
        publish(runner, output)


def smoke(runner, version, archive):
    identity = json.loads(capture(["scripts/smoke-skua", runner, archive]))
    if identity["build"].partition("+")[0] != version:
        sys.exit(f"Expected Mira {version}, got {identity['build']}.")


def build_app(work, *, release):
    app = work / "Mira.app"
    run(["cargo", "build", "--profile", "release" if release else "dev", "--locked"])
    version = capture(["cargo", "pkgid", "--locked", "-p", "mira"]).strip().split("#")[-1].split("@")[-1]
    binary = Path("target") / ("release" if release else "debug") / "mira"
    run(["scripts/bundle-app", binary, app, version])
    resources = app / "Contents/Resources"
    archive = work / "scripts.tar"
    run(["git", "archive", "-o", archive, "HEAD", "script-packages"])
    run(["tar", "-xf", archive, "-C", resources])
    local = Path("target/Resources/skua")
    if release:
        build_runner(work, version).rename(resources / "skua")
    elif (
        os.access(local / SKUA_CONTENTS / "MacOS/Mira.Skua", os.X_OK)
        and (local / SKUA_CONTENTS / "Resources/Mira.Skua.dll").is_file()
        and (local / "runtime.json").is_file()
        and (local / "runtime.json").read_bytes() == Path("skua/runtime.json").read_bytes()
    ):
        run(["cp", "-cRH", local, resources / "skua"])
    return version


def handle_interrupts():
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, interrupt)


if __name__ == "__main__":
    handle_interrupts()
    if sys.argv[1] == "--dev-runner":
        dev_runner(Path(sys.argv[2]), Path(sys.argv[3]))
        sys.exit(0)
    version, destination, *options = sys.argv[1:]
    output = Path(destination)
    if output.is_symlink() or (
        output.is_dir() and any(output.iterdir())
        and not (output / SKUA_CONTENTS / "Resources/Mira.Skua.dll").is_file()
        and not (output / "Mira.Skua.dll").is_file()
    ):
        sys.exit(f"Refusing to replace {output}. Choose an empty directory or an existing runner.")
    with workspace(output.parent) as work:
        runner = build_runner(work, version)
        if options != ["--dev"]:
            smoke(runner, version, runtime_archive())
        publish(runner, output)
