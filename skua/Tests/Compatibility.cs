using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;

namespace Mira.Skua.Tests;

sealed record Compatibility(string? ReceiptCommit, string Fingerprint, int Files, int Rows, string[] Unlisted)
{
    private sealed record Row(string? Name, string Path);
    public sealed record Result(string? Class, string? Error, string[] Diagnostics);

    public string Runner => typeof(Compiler).Assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()!.InformationalVersion;
    public string Runtime => System.Runtime.InteropServices.RuntimeInformation.FrameworkDescription;
    public int Listed => Entries.Count;
    public int Compiled => Entries.Values.Count(entry => entry.Error is null);
    public int Failed => Listed - Compiled;
    public List<string> Excluded { get; } = [];
    public SortedDictionary<string, Result> Entries { get; } = new(StringComparer.Ordinal);
    public ApiUsage Usage { get; } = new();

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
        var report = new Compatibility(commit, fingerprint, snapshot.Count, rows.Length, unlisted);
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
                    report.Entries.Add(path, CheckEntry(compiler, path, snapshot));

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

    private static Result CheckEntry(Compiler compiler, string path, IReadOnlyDictionary<string, string> snapshot)
    {
        for (var folder = Path.GetDirectoryName(path); !string.IsNullOrEmpty(folder); folder = Path.GetDirectoryName(folder))
        {
            var core = Path.Combine(folder, "CoreBots.cs");
            if (snapshot.ContainsKey(core))
                return new Result(null, $"The compatibility check doesn't support the nested scripts root at {core}.", []);
        }
        try
        {
            var (entry, _) = compiler.CompileOnly(path);
            // Cyclic includes can give two distinct entries the same assembly cache key.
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
