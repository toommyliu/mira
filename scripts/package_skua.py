import ctypes
import errno
import filecmp
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager, suppress
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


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
    output.mkdir(parents=True, exist_ok=True)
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


def build_local():
    with workspace(Path("target/Resources")) as work:
        staged = work / "skua"
        run([
            "dotnet", "publish", "skua/Host/Mira.Skua.csproj", "-c", "Release",
            "--self-contained", "false", "--disable-build-servers", "-o", staged, "-nologo", "-v", "q",
        ])
        if not (staged / "Mira.Skua.dll").is_file():
            sys.exit("Missing local Skua runner.")
        publish(staged, work.parent / "skua")


def build_runner(version):
    print("Private build only. The runner still contains assemblies derived from auqw/Skua.", file=sys.stderr)
    with workspace(Path("target/skua-runner")) as work:
        return build(work, version)


def build(work, version):
    # Killed SDK processes cannot remove their diagnostic sockets and pipes.
    env = {**os.environ, "DOTNET_EnableDiagnostics": "0", "TMPDIR": str(work.resolve())}
    sdk = capture(["dotnet", "--version"], env=env).strip()
    run([
        "dotnet", "publish", "skua/Host/Mira.Skua.csproj", "-c", "Release", "-r", "osx-arm64",
        "--self-contained", "true", "--disable-build-servers",
        "--artifacts-path", work / "build", "-o", work / "runner",
        "-p:DebugType=None", f"-p:MiraVersion={version}", "-nologo", "-v", "q",
    ], env=env)

    runner = work / "runner"
    notices = runner / "notices"
    assets = json.loads((work / "build/obj/Mira.Skua/project.assets.json").read_text())
    libraries = json.loads((runner / "Mira.Skua.deps.json").read_text())["libraries"]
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
    skua = Path("skua/vendor/Skua/COMMIT").read_text().strip()
    notice = Path("skua/runner-notice.txt").read_text()
    (notices / "README.txt").write_text(notice.format(skua=skua))

    staged = work / "package"
    staged.mkdir()
    archive = staged / "Mira.Skua-osx-arm64.zip"
    with ZipFile(archive, "w") as output:
        for path in sorted(runner.rglob("*")):
            if path.is_file():
                entry = ZipInfo(path.relative_to(runner).as_posix())
                entry.external_attr = (0o100755 if entry.filename in ("Mira.Skua", "createdump") else 0o100644) << 16
                output.writestr(entry, path.read_bytes(), compress_type=ZIP_DEFLATED)

    identity = json.loads(capture(["scripts/smoke-skua", archive], env=env))
    if identity["build"].partition("+")[0] != version:
        sys.exit(f"Expected Mira {version}, got {identity['build']}.")
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    manifest = dict(identity, sdk=sdk, asset=archive.name, bytes=archive.stat().st_size, sha256=digest)
    (staged / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    destination = work.parent / digest
    try:
        staged.replace(destination)
    except OSError as error:
        if error.errno not in (errno.EEXIST, errno.ENOTEMPTY):
            raise
        # Another build may have published the same archive first.
        for source in staged.iterdir():
            existing = destination / source.name
            if not existing.is_file() or not filecmp.cmp(source, existing, shallow=False):
                sys.exit(f"Conflicting runner output at {destination}. Move it aside and rebuild.")
    return destination


def handle_interrupts():
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, interrupt)


if __name__ == "__main__":
    handle_interrupts()
    if len(sys.argv) == 1:
        build_local()
    elif sys.argv[1] == "--smoke":
        print(capture(["scripts/smoke-skua", sys.argv[2]]), end="")
    else:
        print(f"Verified private runner in {build_runner(sys.argv[1])}")
