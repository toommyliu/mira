using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Emit;
using Mira.Skua.Protocol;

namespace Mira.Skua;

sealed partial class Compiler(string scripts, string cache, IReadOnlyDictionary<string, string>? snapshot = null, Action<CSharpCompilation>? inspect = null)
{
    private readonly JsonObject? outputs = snapshot is null ? new() : null;
    private readonly Files files = new(scripts, snapshot);
    private readonly Lazy<List<MetadataReference>> references = new(References);
    private Lazy<(Built Build, HashSet<string> Paths)>? snapshotCore;

    private const string Version = "mira-skua-compile-7";
    private const string Include = "//cs_include ";
    private const string Pruned = ".pruned-";
    private const string Staging = ".tmp-";
    private static readonly TimeSpan Unused = TimeSpan.FromDays(7);

    private static readonly string[] CoreFiles = ["CoreBots.cs", "CoreFarms.cs", "CoreAdvanced.cs", "CoreStory.cs", "CoreDailies.cs"];

    private static readonly string[] Usings =
    [
        "System", "System.Collections", "System.Collections.Generic", "System.Diagnostics", "System.Drawing",
        "System.Dynamic", "System.Globalization", "System.IO", "System.Linq", "System.Net", "System.Net.Http",
        "System.Reflection", "System.Runtime.CompilerServices", "System.Text", "System.Text.RegularExpressions",
        "System.Threading", "System.Threading.Tasks", "System.Timers", "System.Windows.Forms", "Skua.Core",
        "Skua.Core.Interfaces", "Skua.Core.Models", "Skua.Core.Models.Items", "Skua.Core.Models.Monsters",
        "Skua.Core.Models.Players", "Skua.Core.Models.Quests", "Skua.Core.Models.Servers", "Skua.Core.Models.Shops",
        "Skua.Core.Models.Skills", "Skua.Core.Models.Auras", "Skua.Core.Models.Factions", "Skua.Core.Options",
        "Skua.Core.Utils", "CommunityToolkit.Mvvm.DependencyInjection", "Newtonsoft.Json", "Newtonsoft.Json.Linq",
    ];

    private static readonly CSharpParseOptions Parsing = new(LanguageVersion.Latest);

    public static int Run(string scripts, string cache, string entry, bool inspect)
    {
        JsonObject printed;
        try
        {
            printed = new JsonObject { ["ok"] = Compile(scripts, cache, entry.Replace('\\', '/'), inspect) };
        }
        catch (Failure failure)
        {
            printed = new JsonObject { ["error"] = failure.Json() };
        }
        Console.Out.WriteLine(printed.ToJsonString());
        return 0;
    }

    internal static JsonObject Compile(string scripts, string cache, string entry, bool inspect = false)
    {
        var compiler = new Compiler(scripts, cache);
        var (built, core, _) = compiler.CompileOnly(entry);
        Prune(cache);
        return new JsonObject
        {
            ["assembly"] = built.Assembly,
            ["core"] = core?.Assembly,
            ["class"] = built.Class,
            ["sources"] = compiler.files.Sources,
            ["sourceHashes"] = compiler.files.SourceHashes,
            ["options"] = compiler.Describe(built, core, inspect),
            ["outputs"] = compiler.outputs,
        };
    }

    internal (Built Entry, Built? Core, string[] Sources) CompileOnly(string entry)
    {
        var closure = files.Closure(files.Find(entry) ?? throw new Failure($"Couldn't find {entry} in the Skua scripts."));
        Built? core = null;
        IEnumerable<string> corePaths = [];
        if (closure.Any(file => CoreFiles.Contains(file.Path)))
        {
            (core, corePaths) = snapshot is null ? BuildCore() : (snapshotCore ??= new(BuildCore)).Value;
            closure.RemoveAll(file => corePaths.Contains(file.Path));
            if (closure.Count == 0)
                throw new Failure($"{entry} is a shared helper.");
        }
        var entryReferences = core is null
            ? references
            : new Lazy<List<MetadataReference>>(() => [.. references.Value, MetadataReference.CreateFromFile(core.Assembly)]);
        var built = Build("Entry", closure, entryReferences, entry, core?.Key, closure[^1]);
        return (built, core, [.. closure.Select(file => file.Path), .. corePaths]);
    }

    private (Built Build, HashSet<string> Paths) BuildCore()
    {
        var sources = files.Closure(CoreFiles.Select(files.Find).OfType<Source>());
        var build = Build(RunContext.Core, sources, references, "the Skua core scripts");
        return (build, sources.Select(source => source.Path).ToHashSet(StringComparer.Ordinal));
    }

    private byte[] Output(string path, byte[] digest)
    {
        if (outputs is not null)
            outputs[path] = Convert.ToHexStringLower(digest);
        return digest;
    }

    private Built Build(
        string name, List<Source> sources, Lazy<List<MetadataReference>> references, string label,
        string? depends = null, Source? entry = null)
    {
        var key = Key(sources, depends, entry);
        var folder = Path.Combine(cache, key);
        var assembly = Path.Combine(folder, name + ".dll");
        string? found = null;
        string Checksum(string directory)
        {
            using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            hash.AppendData(Encoding.UTF8.GetBytes(key));
            void Add(string file)
            {
                using var stream = File.OpenRead(Path.Combine(directory, file));
                hash.AppendData(Output(Path.Combine(folder, file), SHA256.HashData(stream)));
            }
            Add(name + ".dll");
            Add(name + ".pdb");
            if (entry is not null)
            {
                var bytes = File.ReadAllBytes(Path.Combine(directory, "class.txt"));
                found = Encoding.UTF8.GetString(bytes);
                hash.AppendData(Output(Path.Combine(folder, "class.txt"), SHA256.HashData(bytes)));
            }
            var checksum = Convert.ToHexString(hash.GetHashAndReset());
            Output(Path.Combine(folder, "build.sha256"), SHA256.HashData(Encoding.UTF8.GetBytes(checksum)));
            return checksum;
        }

        bool Intact()
        {
            try
            {
                return File.ReadAllText(Path.Combine(folder, "build.sha256")) == Checksum(folder);
            }
            catch (IOException)
            {
                return false;
            }
        }

        if (Directory.Exists(folder) && Intact())
        {
            Directory.SetLastWriteTimeUtc(folder, DateTime.UtcNow);
            return new Built(key, assembly, found, folder);
        }

        if (Directory.Exists(folder))
            Directory.Move(folder, $"{folder}{Pruned}{Guid.NewGuid():N}");

        var trees = sources.Select(source => CSharpSyntaxTree.ParseText(source.Text, Parsing, source.Path, Encoding.UTF8)).ToList();
        trees = Rewrite.Stubs(trees);
        trees.Add(CSharpSyntaxTree.ParseText(string.Concat(Usings.Select(name => $"global using {name};\n")), Parsing, "<usings>", Encoding.UTF8));
        var compilation = CSharpCompilation.Create(name, trees, references.Value, new CSharpCompilationOptions(
            OutputKind.DynamicallyLinkedLibrary,
            optimizationLevel: OptimizationLevel.Release,
            deterministic: true,
            concurrentBuild: true,
            nullableContextOptions: NullableContextOptions.Disable));
        compilation = Rewrite.Semantic(compilation);
        inspect?.Invoke(compilation);
        if (entry is not null)
            found = EntryClass(compilation, compilation.SyntaxTrees.First(tree => tree.FilePath == entry.Path))
                ?? throw new Failure($"{entry.Path} has no class with ScriptMain(IScriptInterface).");

        var staging = $"{folder}{Staging}{Guid.NewGuid():N}";
        Directory.CreateDirectory(staging);
        try
        {
            using (var dll = File.Create(Path.Combine(staging, name + ".dll")))
            using (var pdb = File.Create(Path.Combine(staging, name + ".pdb")))
            {
                var emitted = compilation.Emit(dll, pdb, options: new EmitOptions(debugInformationFormat: DebugInformationFormat.PortablePdb));
                if (!emitted.Success)
                    throw new Failure($"Couldn't compile {label}.", emitted.Diagnostics.Where(diagnostic => diagnostic.Severity == DiagnosticSeverity.Error));
            }
            if (found is not null)
                File.WriteAllText(Path.Combine(staging, "class.txt"), found);
            File.WriteAllText(Path.Combine(staging, "build.sha256"), Checksum(staging));
            try
            {
                Directory.Move(staging, folder);
            }
            catch (IOException) when (Intact())
            {
            }
        }
        finally
        {
            if (Directory.Exists(staging))
                Directory.Delete(staging, recursive: true);
        }
        return new Built(key, assembly, found, folder);
    }

    private static void Prune(string cache)
    {
        var now = DateTime.UtcNow;
        var cutoff = now - Unused;
        var timedOut = now.AddMinutes(-2);
        bool Expired(DirectoryInfo build) => build.Name.Contains(Pruned)
            || build.LastWriteTimeUtc < (build.Name.Contains(Staging) ? timedOut : cutoff);

        try
        {
            foreach (var build in new DirectoryInfo(cache).EnumerateDirectories().Where(Expired).ToList())
            {
                var doomed = build.Name.Contains(Pruned) ? build.FullName : $"{build.FullName}{Pruned}{Guid.NewGuid():N}";
                try
                {
                    if (doomed != build.FullName)
                        build.MoveTo(doomed);
                    Directory.Delete(doomed, recursive: true);
                }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException)
                {
                }
            }
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
        }
    }

    private static string? EntryClass(CSharpCompilation compilation, SyntaxTree tree)
    {
        var model = compilation.GetSemanticModel(tree);
        foreach (var method in tree.GetRoot().DescendantNodes().OfType<Microsoft.CodeAnalysis.CSharp.Syntax.MethodDeclarationSyntax>())
        {
            if (method.Identifier.ValueText != "ScriptMain" || method.ParameterList.Parameters.Count != 1)
                continue;
            if (model.GetDeclaredSymbol(method)?.ContainingType is { } type)
                return Metadata(type);
        }
        return null;
    }

    private static string Metadata(INamedTypeSymbol type)
    {
        var name = type.MetadataName;
        if (type.ContainingType is { } outer)
            return Metadata(outer) + "+" + name;
        return type.ContainingNamespace is { IsGlobalNamespace: false } space ? space.ToDisplayString() + "." + name : name;
    }

    private JsonNode Describe(Built entry, Built? core, bool inspect)
    {
        var described = Path.Combine(entry.Folder, inspect ? "preview.json" : "options.json");
        string Checksum(byte[] digest) =>
            Convert.ToHexString(SHA256.HashData([.. Encoding.UTF8.GetBytes(entry.Key), .. digest]));

        void Record(byte[] digest, string checksum)
        {
            Output(described, digest);
            Output(described + ".sha256", SHA256.HashData(Encoding.UTF8.GetBytes(checksum)));
        }

        try
        {
            if (File.Exists(described))
            {
                var bytes = File.ReadAllBytes(described);
                var digest = SHA256.HashData(bytes);
                var checksum = Checksum(digest);
                if (File.ReadAllText(described + ".sha256") == checksum
                    && JsonNode.Parse(bytes) is JsonObject cached && cached["unread"] is null)
                {
                    Record(digest, checksum);
                    return cached;
                }
            }
        }
        catch (Exception error) when (error is IOException or JsonException)
        {
        }
        var options = inspect
            ? Inspect(entry, core)
            : ReadOptions(entry.Assembly, entry.Class!, core?.Assembly);
        var result = JsonNode.Parse(options)!;
        if (result["unread"] is null)
        {
            var staging = described + ".tmp-" + Guid.NewGuid().ToString("N");
            File.WriteAllBytes(staging, options);
            File.Move(staging, described, overwrite: true);
            var digest = SHA256.HashData(options);
            var checksum = Checksum(digest);
            File.WriteAllText(staging, checksum);
            File.Move(staging, described + ".sha256", overwrite: true);
            Record(digest, checksum);
        }
        return result;
    }

    public static int Describe(string assembly, string type, string core)
    {
        var output = Console.OpenStandardOutput();
        Console.SetOut(TextWriter.Null);
        output.Write(ReadOptions(assembly, type, core.Length == 0 ? null : core));
        return 0;
    }

    private static byte[] ReadOptions(string assembly, string type, string? core)
    {
        var context = new RunContext("describe", core);
        try
        {
            return context.Runner().Describe(new Start(0, assembly, core, type, assembly, "{}"u8.ToArray()));
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"Couldn't read the script's options: {error}");
            var cause = error is System.Reflection.TargetInvocationException { InnerException: { } inner } ? inner : error;
            var origin = cause.StackTrace?.Split('\n', StringSplitOptions.TrimEntries).FirstOrDefault();
            return JsonSerializer.SerializeToUtf8Bytes(new JsonObject
            {
                ["fields"] = new JsonArray(),
                ["unread"] = string.IsNullOrEmpty(origin) ? cause.Message : $"{cause.Message} ({origin})",
            });
        }
        finally
        {
            context.Unload();
        }
    }

    // Script constructors run while reading options. Only the compiler may write to the cache.
    private static byte[] Inspect(Built entry, Built? core)
    {
        const string profile = """
            (version 1)
            (deny default)
            (import "dyld-support.sb")
            (allow process-exec (literal (param "DOTNET")))
            (allow sysctl-read file-read-metadata)
            (allow file-read* file-map-executable
                (subpath "/System") (subpath "/usr/lib") (subpath "/usr/share")
                (literal "/dev/urandom") (literal "/dev/random") (literal "/dev/null")
                (subpath (param "RUNTIME")) (subpath (param "BUNDLE"))
                (literal (param "ENTRY")) (literal (param "CORE")))
            """;
        var dotnet = Environment.ProcessPath!;
        var start = new ProcessStartInfo("/usr/bin/sandbox-exec") { RedirectStandardOutput = true };
        start.Environment.Clear();
        start.Environment["DOTNET_EnableDiagnostics"] = "0";
        start.Environment["MIRA_SKUA_DIR"] = Environment.GetEnvironmentVariable("MIRA_SKUA_DIR");
        void Allow(string key, string path)
        {
            var actual = RealPath(path, 0) ?? throw new Failure($"Couldn't resolve {path}.");
            start.ArgumentList.Add("-D");
            start.ArgumentList.Add($"{key}={actual}");
        }
        Allow("DOTNET", dotnet);
        Allow("RUNTIME", Path.GetDirectoryName(dotnet)!);
        Allow("BUNDLE", AppContext.BaseDirectory);
        Allow("ENTRY", entry.Assembly);
        Allow("CORE", core?.Assembly ?? entry.Assembly);
        foreach (var arg in new[] { "-p", profile, dotnet, typeof(Compiler).Assembly.Location, "describe", entry.Assembly, entry.Class!, core?.Assembly ?? "" })
            start.ArgumentList.Add(arg);
        using var child = Process.Start(start)!;
        using var buffer = new MemoryStream();
        child.StandardOutput.BaseStream.CopyTo(buffer);
        child.WaitForExit();
        if (child.ExitCode != 0 || buffer.Length == 0)
            throw new Failure("Couldn’t read this script’s options.");
        return buffer.ToArray();
    }

    private static List<MetadataReference> References()
    {
        var framework = RuntimeEnvironment.GetRuntimeDirectory();
        using var deps = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(framework, "Microsoft.NETCore.App.deps.json")));
        var root = deps.RootElement;
        var target = root.GetProperty("runtimeTarget").GetProperty("name").GetString()!;
        var runtime = root.GetProperty("targets").GetProperty(target).EnumerateObject()
            .Single(library => library.Name.StartsWith("Microsoft.NETCore.App.Runtime.", StringComparison.Ordinal))
            .Value.GetProperty("runtime").EnumerateObject()
            .Select(file => Path.Combine(framework, file.Name));
        var api = RunContext.Private.Select(name => Path.Combine(AppContext.BaseDirectory, name + ".dll"));
        return runtime.Concat(api).DistinctBy(Path.GetFileName, StringComparer.OrdinalIgnoreCase)
            .Select(path => (MetadataReference)MetadataReference.CreateFromFile(path)).ToList();
    }

    private string Key(List<Source> sources, string? depends, Source? entry)
    {
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        void Add(string text) => hash.AppendData(Encoding.UTF8.GetBytes(text + "\0"));
        Add(Version);
        Add(typeof(Compiler).Module.ModuleVersionId.ToString());
        Add(typeof(CSharpCompilation).Module.ModuleVersionId.ToString());
        Add(Environment.GetEnvironmentVariable("MIRA_SKUA_COMPILER_ID") ?? string.Empty);
        Add(scripts);
        Add(RuntimeInformation.FrameworkDescription);
        Add(depends ?? string.Empty);
        if (entry is not null)
            Add(entry.Path);
        foreach (var path in RunContext.Private)
            Add(Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, path + ".dll")))));
        foreach (var source in sources.OrderBy(source => source.Path, StringComparer.Ordinal))
        {
            Add(source.Path);
            Add(source.Text);
            if (source.Target is { } target)
                Add(target);
        }
        return Convert.ToHexString(hash.GetHashAndReset())[..32].ToLowerInvariant();
    }

    internal sealed record Built(string Key, string Assembly, string? Class, string Folder);

    [LibraryImport("libc", EntryPoint = "realpath", StringMarshalling = StringMarshalling.Utf8)]
    private static partial string? RealPath(string path, nint buffer);

    private sealed record Source(string Path, string Text, string? Target = null);

    private sealed class Files
    {
        private readonly string root;
        private readonly IReadOnlyDictionary<string, string>? snapshot;
        private readonly Dictionary<string, string> paths = new(StringComparer.OrdinalIgnoreCase);

        private readonly HashSet<string> indexed = new(StringComparer.OrdinalIgnoreCase);
        private readonly Dictionary<string, Source> read = new();
        public JsonObject Sources { get; } = new();
        public JsonObject SourceHashes { get; } = new();

        public Files(string root, IReadOnlyDictionary<string, string>? snapshot)
        {
            this.root = root;
            this.snapshot = snapshot;
            if (snapshot is not null)
                foreach (var path in snapshot.Keys)
                    paths.TryAdd(path, path);
        }

        private string? Resolve(string relative)
        {
            if (snapshot is not null)
                return paths.GetValueOrDefault(relative);
            var directory = string.Empty;
            foreach (var part in relative.Split('/'))
            {
                var parent = Path.Combine(root, directory);
                if (indexed.Add(directory) && Directory.Exists(parent))
                {
                    foreach (var child in Directory.EnumerateFileSystemEntries(parent))
                    {
                        var path = Path.Combine(directory, Path.GetFileName(child));
                        paths.TryAdd(path, path);
                    }
                }
                if (!paths.TryGetValue(Path.Combine(directory, part), out var actual))
                    return null;
                directory = actual;
            }
            return directory.EndsWith(".cs", StringComparison.OrdinalIgnoreCase)
                && File.Exists(Path.Combine(root, directory)) ? directory : null;
        }

        public Source? Find(string relative)
        {
            var normalized = relative.Trim().Replace('\\', '/');
            if (normalized.StartsWith("Scripts/", StringComparison.OrdinalIgnoreCase))
                normalized = normalized["Scripts/".Length..];
            if (!Path.IsPathRooted(normalized) && Resolve(normalized) is { } actual)
                return Read(actual);
            var outside = relative.Trim();
            if (!Path.IsPathRooted(outside))
            {
                if (snapshot is null)
                    Sources[Path.Combine(root, normalized)] = null;
                return null;
            }
            if (Resolve(Path.GetRelativePath(root, outside).Replace('\\', '/')) is { } inside)
                return Read(inside);
            if (snapshot is not null)
                throw new Failure($"The compatibility check doesn't support absolute includes outside the snapshot ({outside}).");
            return File.Exists(outside) ? Read(outside) : null;
        }

        private Source Read(string name)
        {
            if (snapshot is not null)
                return new Source(name, snapshot[name]);
            if (read.TryGetValue(name, out var source))
                return source;
            var path = Path.Combine(root, name);
            var target = RealPath(path, 0) ?? throw new Failure($"Couldn't resolve {path}.");
            var bytes = File.ReadAllBytes(target);
            Sources[path] = target;
            var hash = Convert.ToHexStringLower(SHA256.HashData(bytes));
            SourceHashes[path] = hash;
            using var reader = new StreamReader(new MemoryStream(bytes));
            return read[name] = new Source(name, reader.ReadToEnd(), target);
        }

        public List<Source> Closure(IEnumerable<Source> starts, bool stopAtCore = false)
        {
            var seen = new Dictionary<string, Source>(StringComparer.OrdinalIgnoreCase);
            var order = new List<Source>();
            void Visit(Source source)
            {
                if (!seen.TryAdd(source.Path, source))
                    return;
                if (stopAtCore && CoreFiles.Contains(source.Path))
                {
                    order.Add(source);
                    return;
                }
                foreach (var line in source.Text.Split('\n'))
                {
                    var trimmed = line.Trim();
                    if (!trimmed.StartsWith(Include, StringComparison.Ordinal))
                        continue;
                    var included = trimmed[Include.Length..];
                    Visit(Find(included) ?? throw new Failure($"{source.Path} includes {included.Trim()}, which isn't in the Skua scripts."));
                }
                order.Add(source);
            }
            foreach (var start in starts)
                Visit(start);
            return order;
        }

        public List<Source> Closure(Source entry) => Closure([entry], stopAtCore: snapshot is not null);
    }

    public sealed class Failure(string message, IEnumerable<Diagnostic>? diagnostics = null) : Exception(message)
    {
        public IEnumerable<Diagnostic> Diagnostics { get; } = diagnostics ?? [];

        public JsonObject Json() => new()
        {
            ["message"] = Message,
            ["diagnostics"] = new JsonArray(Diagnostics.Select(diagnostic =>
            {
                var span = diagnostic.Location.GetLineSpan();
                return (JsonNode)new JsonObject
                {
                    ["file"] = span.Path,
                    ["line"] = span.StartLinePosition.Line + 1,
                    ["column"] = span.StartLinePosition.Character + 1,
                    ["message"] = diagnostic.GetMessage(),
                };
            }).ToArray()),
        };
    }
}
