# C# support on Apple silicon

The runner contains assemblies derived from [auqw/Skua](https://github.com/auqw/Skua).

## Development

`cargo run` and `scripts/build-app --debug` work without .NET. To enable C# locally, run `scripts/build-skua` on an Apple silicon Mac with Cargo, Python 3, the .NET 10 SDK and NuGet access for restore. Repeat after changing C# sources. The command builds and tests the runner before replacing `target/Resources/skua`. Pass a directory to write a separate copy.

`cargo run` links the default directory into the development app. A debug app build copies it if present. Neither command installs or rebuilds the runner.

## Packaging

`scripts/package-app` builds the C# runner and Roslyn in `Mira.app/Contents/Resources/skua`. Stable and nightly releases publish the Apple silicon .NET runtime archive alongside `Mira.zip` and `Mira.dmg`. Mira downloads it from the matching GitHub release on first use, verifies its size and SHA-512, and installs it under `~/Library/Application Support/Mira/dotnet/<version>`. App updates can fetch a new runtime while the current version is still in use.

The build tools cache the verified archive in `target/`. They try the latest stable release and then Microsoft. Debug builds, `scripts/build-app --release` and `scripts/install-app` can use this local archive before a release exists.

Run `scripts/smoke-skua <runner-directory> [runtime-archive]` on a trusted local build. It extracts the runtime into a temporary directory, runs the compiler and worker with an empty search path, and checks option discovery, completion and cancellation. Run `python3 -m unittest discover -s scripts -p 'test_package_*.py'` for packaging and interruption tests without an SDK.

To update .NET, set the version, byte count and SHA-512 in [runtime.json](runtime.json) for the macOS Arm64 runtime tarball in [Microsoft’s .NET 10 releases](https://builds.dotnet.microsoft.com/dotnet/release-metadata/10.0/releases.json). Run `scripts/build-skua` to check the new patch. System .NET updates do not service this copy.
