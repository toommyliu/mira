# Local Skua compatibility check

Run this explicit test on a Mac with the .NET 10 SDK and a local script collection.

```sh
dotnet run -c Release --project skua/Tests -- \
    -explicit only -method Mira.Skua.Tests.CompatibilityTests.Check_collection -showLiveOutput
```

The default input is `~/Mira/skua/Scripts`. Set `MIRA_SKUA_TEST_HOME` to the absolute path of another folder containing `Scripts` to check a different snapshot. Keep the collection and reports local, outside the repository, CI and release artifacts.

The test writes a fresh JSON report under `~/.local/state/mira/skua`. Without a baseline, it records failures and requires at least one entry to compile. Set `MIRA_SKUA_BASELINE` to an earlier report's absolute path and rerun the command to compare the same snapshot and entry set. The check fails if a previously compiling entry fails or resolves to another class.

- `Fingerprint` covers the paths and bytes of `scripts.json` and all C# sources under the root, including local edits. `ReceiptCommit` comes from the optional install receipt.
- `Runner` includes the build's Git revision. `Assemblies` records the SHA-256 of each private DLL referenced by the compiler. Changes to these hashes or the .NET runtime are informational. Older reports without hashes can still be compared.
- `Entries` records the class or error for each distinct path listed by Mira. The check supports one scripts root. It counts nested roots containing their own `CoreBots.cs` and absolute includes outside the snapshot as unsupported failures. Absolute includes inside the snapshot use the captured source. `Excluded` accounts for other manifest rows. `Unlisted` contains C# files absent from the manifest.
- `Usage.Members` inventories external symbols bound in rewritten entries and helpers, including partial bindings in failing entries. The comparison uses C# signatures with constructed generic types, independent of which private assembly provides them. It ignores Mira's injected `Mira.Skua.Bot.Faults` helpers in both reports.

The check fails if a previously observed signature or named argument disappears, a member's kind or result type changes, or the observed defaults for omitted arguments change. For example, changing an omitted timeout from 10 to 5 fails even if the call still compiles. Added signatures are reported for review.

`Calls` records where each invocation, constructor call or indexer access ends in the rewritten source. These locations catch calls switching overloads even when both signatures remain in use. Older reports without `Calls` support only the collection-wide comparison. Review `Dynamic` and `Flash` separately for late binding and computed targets.

The check compiles in a disposable cache. It never loads script assemblies for execution, discovers options or invokes scripts. A successful emit only establishes compile compatibility. Verify runtime behavior separately with original fixtures and the offline transport.
