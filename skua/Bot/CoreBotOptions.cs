using Skua.Core.Models;

namespace Mira.Skua.Bot;

static class CoreBotOptions
{
    public static bool AntiLagRendersMinimal(string? username)
    {
        if (string.IsNullOrEmpty(username))
            return false;
        var path = Path.Combine(ClientFileSources.SkuaOptionsDIR, $"CBO_Storage({username.ToLowerInvariant()}).txt");
        if (!File.Exists(path))
            return false;
        var lines = File.ReadAllLines(path);
        return Switch(lines, "AntiLag", true) && Switch(lines, "MinimalRendering", false);
    }

    private static bool Switch(string[] lines, string key, bool preset)
    {
        var line = lines.FirstOrDefault(line => line.StartsWith(key, StringComparison.Ordinal));
        var value = line?.Split(": ").ElementAtOrDefault(1);
        return string.IsNullOrWhiteSpace(value) || value == "fail" ? preset : value == "True";
    }
}
