# C# support on Apple silicon

The runner contains assemblies derived from [auqw/Skua](https://github.com/auqw/Skua).

## Development

Run `scripts/build-skua` to enable C# locally and after changing C# sources. It requires Cargo, Python 3, the .NET 10 SDK and NuGet access.

`cargo run` links `target/Resources/skua`. `scripts/build-app --debug` copies it if present. Both work without .NET.

## Packaging

Mira bundles the runner and Roslyn. Each release ships .NET separately. Mira verifies and installs it in `~/Library/Application Support/Mira/dotnet/<version>` on first use.

To update .NET, edit [runtime.json](runtime.json) with the [macOS Arm64 runtime version and SHA-512](https://builds.dotnet.microsoft.com/dotnet/release-metadata/10.0/releases.json) and the archive’s byte count. Verify with `scripts/build-skua`.

## Tests

```sh
scripts/smoke-skua target/Resources/skua
python3 -m unittest discover -s scripts -p 'test_package_*.py'
```
