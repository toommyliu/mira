# Private Apple silicon runner

Run `scripts/build-skua --standalone` on an Apple silicon Mac with Cargo, the .NET 10 SDK, Python 3 and access to NuGet for restore. The command builds in an isolated directory and tests the extracted ZIP before writing `Mira.Skua-osx-arm64.zip` and `manifest.json` under `target/skua-runner/<sha256>/`. Keep both local. The build still contains assemblies derived from [auqw/Skua](https://github.com/auqw/Skua).

Run `scripts/smoke-skua <path-to-local-zip>` to repeat the test offline. It runs the archive's executable with an empty search path and unavailable .NET roots, compiles original fixtures, checks option discovery and exercises completion and cancellation over a Unix socket. Only use a trusted local build.

The build publishes the ZIP and its manifest together. A repeat build reuses matching output. If the digest directory contains an incomplete or different package, move it aside and rebuild.

Run `python3 scripts/test_package_skua.py` to check interrupted builds, subprocess cleanup and repeat publication. These checks use local subprocesses and need no .NET SDK.

The ZIP has no enclosing directory. Preserve execute permission for `Mira.Skua` and `createdump`. Verify the archive size and SHA-256 against a trusted manifest before extraction. Run `./Mira.Skua identity` with a timeout and match its single JSON object against the manifest's `name`, `build`, `protocol`, `rid` and `runtime`. The manifest also records the .NET SDK version in `sdk`, plus `asset`, `bytes` and `sha256`. The build string uses the app version from Cargo, including any nightly suffix. The SDK appends the commit when Git metadata is available. The digest identifies the exact archive, including any local edits.

For each release, review the [latest supported .NET 10 patch](https://dotnet.microsoft.com/en-us/download/dotnet/10.0), set `RuntimeFrameworkVersion` in [the host project](Host/Mira.Skua.csproj) and rebuild. Check the runtime, apphost, dependency notices and new digest together. Updating system .NET on a user's Mac cannot service a private runtime.

`scripts/build-skua [output-directory]` still builds the framework-dependent DLL used by the app.
