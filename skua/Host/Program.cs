using System.Reflection;
using System.Runtime.InteropServices;
using System.Text.Json;
using Mira.Skua;

return args switch
{
    [var command, .. var rest] when Named(rest) is { } named
        && (command == "compile" && !named.ContainsKey("--receipt")
            || command == "compile-installed" && named.ContainsKey("--receipt"))
        && named.GetValueOrDefault("--scripts") is { } scripts
        && named.GetValueOrDefault("--cache") is { } cache
        && named.GetValueOrDefault("--entry") is { } entry => Compiler.Run(scripts, cache, entry, named.GetValueOrDefault("--receipt")),
    ["worker"] => Worker.Run(),
    ["identity"] => Identity(),
    _ => Usage(),
};

static int Identity()
{
    var assembly = typeof(Worker).Assembly;
    Console.WriteLine(JsonSerializer.Serialize(new
    {
        name = assembly.GetName().Name,
        build = assembly.GetCustomAttribute<AssemblyInformationalVersionAttribute>()!.InformationalVersion,
        protocol = Worker.ProtocolVersion,
        rid = RuntimeInformation.RuntimeIdentifier,
        runtime = Environment.Version.ToString(),
    }));
    return 0;
}

static Dictionary<string, string>? Named(string[] rest) =>
    rest.Length % 2 == 0 ? rest.Chunk(2).ToDictionary(pair => pair[0], pair => pair[1]) : null;

static int Usage()
{
    Console.Error.WriteLine("Usage: Mira.Skua (compile | compile-installed --receipt <sha256>) --scripts <dir> --cache <dir> --entry <path> | worker | identity");
    return 2;
}
