using System.Reflection;
using System.Runtime.InteropServices;
using System.Text.Json;
using Mira.Skua;

// A directly spawned helper needs to check in with the Process Manager for Activity Monitor to show its icon.
if (OperatingSystem.IsMacOS() && args is ["compile" or "worker", ..])
    GetCurrentProcess(out _);

[DllImport("/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices")]
static extern short GetCurrentProcess(out ulong serialNumber);

return args switch
{
    ["compile", .. var rest] when Named(rest) is { } named
        && named.GetValueOrDefault("--scripts") is { } scripts
        && named.GetValueOrDefault("--cache") is { } cache
        && named.GetValueOrDefault("--entry") is { } entry =>
            Compiler.Run(scripts, cache, entry, packages: named.GetValueOrDefault("--packages")?.Split(',')),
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
    Console.Error.WriteLine("Usage: Mira.Skua compile --scripts <dir> --cache <dir> --entry <path> [--packages <name,...>] | worker | identity");
    return 2;
}
