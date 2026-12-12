import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo


work = Path(sys.argv[1])
version = sys.argv[2]
sdk = subprocess.check_output(["dotnet", "--version"], text=True).strip()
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

archive = work / "Mira.Skua-osx-arm64.zip"
with ZipFile(archive, "w") as output:
    for path in sorted(runner.rglob("*")):
        if path.is_file():
            entry = ZipInfo(path.relative_to(runner).as_posix())
            entry.external_attr = (0o100755 if entry.filename in ("Mira.Skua", "createdump") else 0o100644) << 16
            output.writestr(entry, path.read_bytes(), compress_type=ZIP_DEFLATED)

identity = json.loads(subprocess.check_output(["scripts/smoke-skua", archive]))
if identity["build"].partition("+")[0] != version:
    sys.exit(f"Expected Mira {version}, got {identity['build']}.")
digest = hashlib.sha256(archive.read_bytes()).hexdigest()
manifest = dict(identity, sdk=sdk, asset=archive.name, bytes=archive.stat().st_size, sha256=digest)
metadata = work / "manifest.json"
metadata.write_text(json.dumps(manifest, indent=2) + "\n")
destination = work.parent / digest
destination.mkdir(exist_ok=True)
archive.replace(destination / archive.name)
metadata.replace(destination / metadata.name)
print(f"Verified private runner in {destination}")
