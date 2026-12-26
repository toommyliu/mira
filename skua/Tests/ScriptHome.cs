using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

sealed class ScriptHome : IDisposable
{
    public ScriptHome() => Scripts = Root.CreateSubdirectory("Scripts").FullName;

    public DirectoryInfo Root { get; } = Directory.CreateTempSubdirectory("mira-skua-");
    public string Scripts { get; }
    public string Cache => Path.Combine(Root.FullName, "cache");

    public void Write(string path, string source) => File.WriteAllText(Path.Combine(Scripts, path), source);

    public JsonObject Compile(string entry) => Compiler.Compile(Scripts, Cache, entry);

    public Start Start(string entry) => Start(entry, out _);

    public Start Start(string entry, out JsonObject built)
    {
        built = Compile(entry);
        return new(1, built["assembly"]!.ToString(), built["core"]?.ToString(), built["class"]!.ToString(), entry, "{}"u8.ToArray());
    }

    public static Outcome Run(Start start, IConnection game) => Run(start, game, out _);

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static Outcome Run(Start start, IConnection game, out WeakReference released)
    {
        var context = new RunContext($"test-run-{start.Run}", start.Core);
        released = new WeakReference(context);
        try
        {
            return context.Runner().Run(start, game);
        }
        finally
        {
            context.Unload();
        }
    }

    public void Dispose() => Root.Delete(recursive: true);
}
