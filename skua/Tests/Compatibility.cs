using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace Mira.Skua.Tests;

sealed record Compatibility(string? ReceiptCommit, string Fingerprint, int Files, int Rows, string[] Unlisted)
{
    private sealed record Row(string? Name, string Path);
    public sealed record Result(string? Class, string? Error, string[] Diagnostics);

    public string Runner { get; init; } = typeof(Compiler).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()!.InformationalVersion;
    public string Runtime { get; init; } = System.Runtime.InteropServices.RuntimeInformation.FrameworkDescription;
    public Dictionary<string, string> Assemblies { get; init; } = [];
    public int Listed => Entries.Count;
    public int Compiled => Entries.Values.Count(entry => entry.Error is null);
    public int Failed => Listed - Compiled;
    public List<string> Excluded { get; init; } = [];
    [JsonRequired] public Dictionary<string, Result> Entries { get; init; } = new(StringComparer.Ordinal);
    public HashSet<string>? CompiledSources { get; init; }
    [JsonRequired] public ApiUsage Usage { get; init; } = new();

    public (List<string> Regressions, List<string> Notes) Compare(Compatibility previous)
    {
        var regressions = new List<string>();
        var notes = new List<string>();
        if (Fingerprint != previous.Fingerprint)
            regressions.Add("The script snapshot changed.");
        if (!Entries.Keys.ToHashSet(StringComparer.Ordinal).SetEquals(previous.Entries.Keys))
            regressions.Add("The set of checked entries changed.");
        if (regressions.Count > 0)
            return (regressions, notes);

        if (Runtime != previous.Runtime)
            notes.Add($"Runtime changed from {previous.Runtime} to {Runtime}.");
        if (previous.Assemblies.Count == 0)
            notes.Add("The baseline has no assembly hashes.");
        else
        {
            foreach (var name in previous.Assemblies.Keys.Union(Assemblies.Keys))
            {
                if (previous.Assemblies.GetValueOrDefault(name) != Assemblies.GetValueOrDefault(name))
                    notes.Add($"Assembly {name} changed.");
            }
        }

        foreach (var (path, result) in Entries)
        {
            var old = previous.Entries[path];
            if (old.Class != result.Class || old.Error != result.Error)
            {
                var changes = old.Error is null ? regressions : notes;
                changes.Add($"{path} changed from {old.Error ?? old.Class} to {result.Error ?? result.Class}.");
            }
            else if (!old.Diagnostics.SequenceEqual(result.Diagnostics))
                notes.Add($"{path} has different diagnostics.");
        }

        bool ReviewGain(string signature, string call)
        {
            if (previous.Usage.ImplicitCalls is null && Usage.ImplicitCalls?.GetValueOrDefault(signature)?.Contains(call) == true)
            {
                notes.Add($"{call} is a newly tracked implicit call to {signature}.");
                return true;
            }
            if (previous.Usage.Initializers is null && Usage.Initializers?.Contains(call) == true)
            {
                notes.Add($"{call} is a newly tracked initializer for {signature}.");
                return true;
            }
            var source = call[..call.LastIndexOf(':', call.LastIndexOf(':') - 1)];
            var failed = previous.CompiledSources is { } sources
                ? !sources.Contains(source)
                : previous.Entries.GetValueOrDefault(source)?.Error is not null;
            (failed ? notes : regressions).Add($"{call} now binds to {signature}.");
            return failed;
        }

        foreach (var (signature, old) in previous.Usage.Members)
        {
            if (ApiUsage.IsFaultHandler(signature))
                notes.Add($"Ignored runner binding {signature}.");
            else if (!Usage.Members.TryGetValue(signature, out var current))
                regressions.Add($"Lost binding {signature} (previously at {old.Example}).");
            else
            {
                if (old.Kind != current.Kind || (old.Results.Count == 0 && old.Type != current.Type))
                    regressions.Add($"{signature} changed from {old.Kind} {old.Type} to {current.Kind} {current.Type}.");
                foreach (var name in old.Named.Except(current.Named))
                    regressions.Add($"{signature} lost named argument {name}.");
                var currentLocations = current.Locations() ?? [];
                if (old.LegacyCalls is { Length: > 0 } legacy)
                {
                    foreach (var call in legacy.Except(currentLocations))
                        regressions.Add($"{call} no longer binds to {signature}.");
                }
                var gainedForReview = false;
                if (old.Locations() is { } locations)
                {
                    foreach (var call in currentLocations.Except(locations))
                        gainedForReview |= ReviewGain(signature, call);
                }
                else if (previous.Usage.ImplicitCalls is null && Usage.ImplicitCalls?.ContainsKey(signature) == true)
                    gainedForReview = true;

                var bindingChanged = false;
                foreach (var (binding, calls) in old.Bindings ?? [])
                {
                    var sites = current.Bindings?.GetValueOrDefault(binding);
                    var lost = calls.FirstOrDefault(call => sites?.Contains(call) != true);
                    if (lost is null)
                        continue;
                    var replacement = current.Bindings?.FirstOrDefault(pair => pair.Value.Contains(lost)).Key;
                    regressions.Add($"{lost} changed binding for {signature} from {binding} to {replacement ?? "none"}.");
                    bindingChanged = true;
                }
                foreach (var (declaration, type) in old.Results)
                {
                    if (current.Results.TryGetValue(declaration, out var result))
                    {
                        if (type != result)
                            regressions.Add($"{signature} result for {declaration} changed from {type} to {result}.");
                    }
                    else if (!bindingChanged)
                        regressions.Add($"{signature} lost declaration {declaration}.");
                }
                if (!bindingChanged && !current.Defaults.SetEquals(old.Defaults))
                {
                    var changes = gainedForReview && current.Defaults.IsSupersetOf(old.Defaults) ? notes : regressions;
                    changes.Add($"{signature} omitted defaults changed from [{string.Join(", ", old.Defaults)}] " +
                        $"to [{string.Join(", ", current.Defaults)}].");
                }
            }
        }
        var tracksCalls = previous.Usage.Initializers is not null || previous.Usage.Members.Values.Any(use => use.Locations() is not null);
        foreach (var signature in Usage.Members.Keys.Except(previous.Usage.Members.Keys))
        {
            var added = Usage.Members[signature];
            if (tracksCalls && added.Locations() is { } calls && calls.Any())
            {
                foreach (var call in calls.Distinct())
                    ReviewGain(signature, call);
            }
            else
                notes.Add($"Added binding {signature} at {added.Example}.");
        }
        return (regressions, notes);
    }

    public static Compatibility Check(string scripts, ITestOutputHelper output)
    {
        var receipt = Path.Combine(scripts, ".mira-install.json");
        string? commit = null;
        if (File.Exists(receipt))
        {
            using var document = JsonDocument.Parse(File.ReadAllBytes(receipt));
            commit = document.RootElement.GetProperty("commit").GetString();
        }

        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        byte[] Read(string path)
        {
            var bytes = File.ReadAllBytes(Path.Combine(scripts, path));
            hash.AppendData(Encoding.UTF8.GetBytes(path + "\0"));
            hash.AppendData(SHA256.HashData(bytes));
            return bytes;
        }

        var rows = JsonSerializer.Deserialize<Row[]>(Read("scripts.json"), JsonSerializerOptions.Web)!;
        var snapshot = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var path in Directory.EnumerateFiles(scripts, "*.cs", SearchOption.AllDirectories)
            .Select(file => Path.GetRelativePath(scripts, file)).Order(StringComparer.Ordinal))
        {
            using var reader = new StreamReader(new MemoryStream(Read(path)));
            snapshot.Add(path, reader.ReadToEnd());
        }
        var fingerprint = Convert.ToHexStringLower(hash.GetHashAndReset());
        var unlisted = snapshot.Keys.Except(rows.Select(row => row.Path), snapshot.Comparer).ToArray();
        var report = new Compatibility(commit, fingerprint, snapshot.Count, rows.Length, unlisted) { CompiledSources = [] };
        foreach (var name in RunContext.Private)
        {
            using var assembly = File.OpenRead(Path.Combine(AppContext.BaseDirectory, name + ".dll"));
            report.Assemblies.Add(name, Convert.ToHexStringLower(SHA256.HashData(assembly)));
        }
        var cache = Directory.CreateTempSubdirectory("mira-skua-check-");
        try
        {
            var compiler = new Compiler(scripts, cache.FullName, snapshot, report.Usage.Inspect);
            foreach (var row in rows.OrderBy(row => row.Path, StringComparer.Ordinal))
            {
                var path = row.Path;
                if (string.IsNullOrWhiteSpace(row.Name) || row.Name.Trim().Equals("null", StringComparison.OrdinalIgnoreCase))
                    report.Excluded.Add($"{path} (unnamed)");
                else if (Path.GetExtension(path) != ".cs" || path.Contains('\\') || !snapshot.ContainsKey(path))
                    report.Excluded.Add($"{path} (missing or invalid path)");
                else if (report.Entries.ContainsKey(path))
                    report.Excluded.Add($"{path} (duplicate)");
                else
                    report.Entries.Add(path, report.CheckEntry(compiler, path, snapshot));

                var visited = report.Listed + report.Excluded.Count;
                if (visited % 250 == 0)
                    output.WriteLine($"Checked {visited}/{rows.Length} manifest rows.");
            }
        }
        finally
        {
            cache.Delete(recursive: true);
        }
        return report;
    }

    private Result CheckEntry(Compiler compiler, string path, IReadOnlyDictionary<string, string> snapshot)
    {
        for (var folder = Path.GetDirectoryName(path); !string.IsNullOrEmpty(folder); folder = Path.GetDirectoryName(folder))
        {
            var core = Path.Combine(folder, "CoreBots.cs");
            if (snapshot.ContainsKey(core))
                return new Result(null, $"The compatibility check doesn't support the nested scripts root at {core}.", []);
        }
        try
        {
            var (entry, _, sources) = compiler.CompileOnly(path);
            CompiledSources!.UnionWith(sources);
            // Keep only the shared helpers on disk between entries.
            Directory.Delete(entry.Folder, recursive: true);
            return new Result(entry.Class, null, []);
        }
        catch (Compiler.Failure error)
        {
            var diagnostics = error.Diagnostics.Select(d => d.ToString()).Order(StringComparer.Ordinal).ToArray();
            return new Result(null, error.Message, diagnostics);
        }
    }
}
