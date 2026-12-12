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
- `CompiledSources` lists the sources in at least one successful entry build, including helpers and shared core dependencies. A listed helper can belong to this set even if it has no `ScriptMain` of its own.
- `Usage.Members` inventories external symbols bound in rewritten entries and helpers, including partial bindings in failing entries. The comparison uses C# signatures with constructed generic types, independent of which private assembly provides them. It ignores Mira's injected `Mira.Skua.Bot.Faults` helpers in both reports.

The check fails if a previously observed signature or named argument disappears, a member's kind or result type changes, or the observed defaults for omitted arguments change. For example, changing an omitted timeout from 10 to 5 fails even if the call still compiles.

`Bindings` groups invocation, constructor and indexer locations by the original declaration and the arguments bound at each call, including base constructor calls, attribute constructors, collection initializer `Add` calls and indexer initializers. Locations point to the end of the call, attribute or collection element in the rewritten source. Implicit base calls point to the end of the constructor name or, for primary and synthesized constructors, the type name. A synthesized constructor uses the first declaration by source path and position across partial declarations. `Results` records the result type by declaration ID so overloads that look identical after generic substitution can be checked separately. Positional and omitted arguments include the zero-based parameter ordinal and name. Omitted arguments also include the bound value.

Changing a call's binding fails the check. A new API call can mean that a member took over a script extension call, even if its signature first appears in the new report. The check flags these gains as regressions in the baseline's `CompiledSources`. It reports gains in other sources and the defaults they introduce for review. Method group references and ordinary property reads contribute signatures without call locations, so a change at one such site can go undetected. Review `Dynamic` and `Flash` separately for late binding and computed targets.

Older reports fall back to standalone entry failures and the first observed result type per signature. When the baseline predates `Usage.Initializers`, newly observed constructor and indexer initializer sites are reported for review. `Usage.ImplicitCalls` maps signatures to locations for implicit base calls, attribute constructors and collection initializer `Add` calls. Baselines without that field treat those newly tracked sites and their additional defaults as notes. Reports with `Calls` still compare locations by constructed signature. Reports without `Bindings` or `Calls` support only the collection-wide comparison. Regenerate early baselines that recorded generic defaults before type substitution.

The check compiles in a disposable cache and reuses the shared core build or its failure for the snapshot. It never loads script assemblies for execution, discovers options or invokes scripts. A successful emit only establishes compile compatibility. Verify runtime behavior separately with original fixtures and the offline transport.
