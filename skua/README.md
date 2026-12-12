# C# support on Apple silicon

Keep builds private while [the runner notice](runner-notice.txt) says “Do not distribute.” The runner contains assemblies derived from [auqw/Skua](https://github.com/auqw/Skua). Stable publication and nightly scheduling are blocked pending clearance.

## Development

`cargo run` and `scripts/build-app --debug` work without .NET. To enable C# locally, run `scripts/build-skua` on an Apple silicon Mac with Cargo, Python 3, the .NET 10 SDK and NuGet access for restore. Repeat after changing C# sources. The command builds and tests the runner before replacing `target/Resources/skua`. Pass a directory to write a separate copy.

`cargo run` links the default directory into the development app. A debug app build copies it if present. Neither command installs or rebuilds the runner.

## Packaging

`scripts/build-app --release`, `scripts/install-app` and `scripts/package-app` build a fresh runner with its own .NET runtime and notices in `Mira.app/Contents/Resources/skua`. Both `Mira.zip` and `Mira.dmg` contain the complete app. Users need no SDK or system runtime.

Run `scripts/smoke-skua <runner-directory>` on a trusted local build to repeat the offline checks. It starts `Mira.Skua` with an empty search path and unavailable .NET roots, compiles fixtures, discovers options and exercises completion and cancellation over a Unix socket. Run `python3 -m unittest discover -s scripts -p 'test_package_*.py'` for packaging and interruption tests without an SDK.

For each release, review the [supported .NET 10 patch](https://dotnet.microsoft.com/en-us/download/dotnet/10.0) and set `RuntimeFrameworkVersion` in [the host project](Host/Mira.Skua.csproj). Rebuild and check the runtime, apphost and dependency notices together. System .NET updates cannot service the bundled runtime.
