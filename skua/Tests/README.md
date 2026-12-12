# Local Skua compatibility check

Run this explicit test on a Mac with the .NET 10 SDK and a local script collection.

```sh
dotnet run -c Release --project skua/Tests -- \
    -explicit only -method Mira.Skua.Tests.CompatibilityTests.Check_collection -showLiveOutput
```

The default input is `~/Mira/skua/Scripts`. Set `MIRA_SKUA_TEST_HOME` to the absolute path of another folder containing `Scripts` to check a different snapshot. Keep the collection and reports local, outside the repository, CI and release artifacts.

The test writes a fresh JSON report under `~/.local/state/mira/skua`. Set `MIRA_SKUA_BASELINE` to an earlier report's absolute path and rerun the command to compare. A different input fingerprint or entry set invalidates the comparison. The test lists changes and fails if a previously compiling entry fails or resolves to a different class. Without a baseline, failures are recorded and at least one entry must compile.

- `Runner` includes the build's Git revision. `ReceiptCommit` comes from the optional install receipt. `Fingerprint` covers the paths and bytes of `scripts.json` and all C# sources, including local edits.
- `Entries` records the class or error for each distinct path listed by Mira. Mira resolves includes from the closest folder containing `CoreBots.cs`. The check reports entries under a nested scripts root as unsupported and counts them as failures. `Excluded` accounts for other manifest rows. `Unlisted` contains C# files absent from the manifest.
- `Usage` inventories bound external symbols in the rewritten entry and helper compilations, including partial bindings in failing entries. It records observed named arguments, omitted defaults and example locations. Check `Dynamic` and `Flash` separately for late binding and computed targets. Locations refer to rewritten sources.

The check compiles in a disposable cache. It never loads script assemblies for execution, discovers options or invokes scripts. A successful emit only establishes compile compatibility. Verify runtime behavior separately with original fixtures and the offline transport.
