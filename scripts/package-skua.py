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
from contextlib import suppress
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


def run(command, *, stop_workers=False, **options):
    global interruptible
    # Popen can be interrupted after fork, before it returns the child's process group.
    interruptible = False
    with subprocess.Popen(command, start_new_session=True, **options) as child:
        try:
            allow_interrupts()
            output, _ = child.communicate()
            interruptible = False
        finally:
            # A terminated dotnet publish can exit zero while its MSBuild workers keep writing.
            if stop_workers or child.returncode != 0:
                # macOS can report EPERM when the group contains only zombies.
                with suppress(ProcessLookupError, PermissionError):
                    os.killpg(child.pid, signal.SIGKILL)
    allow_interrupts()
    if child.returncode:
        raise SystemExit(128 - child.returncode if child.returncode < 0 else child.returncode)
    return output


def build(work, version):
    # Killed SDK processes cannot remove their diagnostic sockets and pipes.
    env = {**os.environ, "DOTNET_EnableDiagnostics": "0", "TMPDIR": str(work.resolve())}
    sdk = run(["dotnet", "--version"], stdout=subprocess.PIPE, text=True, env=env).strip()
    run([
        "dotnet", "publish", "skua/Host/Mira.Skua.csproj", "-c", "Release", "-r", "osx-arm64",
        "--self-contained", "true", "--disable-build-servers",
        "--artifacts-path", work / "build", "-o", work / "runner",
        "-p:DebugType=None", f"-p:MiraVersion={version}", "-nologo", "-v", "q",
    ], env=env, stop_workers=True)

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
    (notices / "README.txt").write_text(f"""Private test build. Do not distribute.
Skua.Core assemblies and generated code derive from https://github.com/auqw/Skua/tree/{skua}.

The .NET runtime, apphost and Roslyn (Microsoft.CodeAnalysis.Common and
Microsoft.CodeAnalysis.CSharp, © Microsoft Corporation) share the MIT license
in dotnet/LICENSE.TXT. Each package's third-party notices accompany it here.
""")

    staged = work / "package"
    staged.mkdir()
    archive = staged / "Mira.Skua-osx-arm64.zip"
    with ZipFile(archive, "w") as output:
        for path in sorted(runner.rglob("*")):
            if path.is_file():
                entry = ZipInfo(path.relative_to(runner).as_posix())
                entry.external_attr = (0o100755 if entry.filename in ("Mira.Skua", "createdump") else 0o100644) << 16
                output.writestr(entry, path.read_bytes(), compress_type=ZIP_DEFLATED)

    identity = json.loads(run(["scripts/smoke-skua", archive], stdout=subprocess.PIPE, env=env))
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
    print(f"Verified private runner in {destination}")


for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
    signal.signal(sig, interrupt)
output = Path("target/skua-runner")
output.mkdir(parents=True, exist_ok=True)
with tempfile.TemporaryDirectory(dir=output, prefix=".build-") as directory:
    try:
        build(Path(directory), sys.argv[1])
    finally:
        interruptible = False
allow_interrupts()
