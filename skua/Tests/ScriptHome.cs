using System.Text.Json.Nodes;

namespace Mira.Skua.Tests;

sealed class ScriptHome : IDisposable
{
    public ScriptHome() => Scripts = Root.CreateSubdirectory("Scripts").FullName;

    public DirectoryInfo Root { get; } = Directory.CreateTempSubdirectory("mira-skua-");
    public string Scripts { get; }
    public string Cache => Path.Combine(Root.FullName, "cache");

    public void Write(string path, string source) => File.WriteAllText(Path.Combine(Scripts, path), source);

    public JsonObject Compile(string entry) => Compiler.Compile(Scripts, Cache, entry);

    public void Dispose() => Root.Delete(recursive: true);
}
