using System.Text.Json.Nodes;
using Mira.Skua.Protocol;

namespace Mira.Skua.Tests;

[Collection<ScriptEnvironment>]
public class CoreBotOptionsTests
{
    private const string Minimal =
        """{"rendering":"minimal","temporary":true}|{"rendering":"full","temporary":true}""";
    private const string LagKiller =
        """{"rendering":"interface-only","temporary":true}|{"rendering":"full","temporary":true}""";

    [Theory]
    [InlineData("AntiLag: True\nMinimalRendering: True\n", "full", Minimal)]
    [InlineData("MinimalRendering: True\n", "full", Minimal)]
    [InlineData("AntiLag: False\nMinimalRendering: True\n", "full", LagKiller)]
    [InlineData("AntiLag: True\nMinimalRendering: False\n", "full", LagKiller)]
    [InlineData(null, "full", LagKiller)]
    [InlineData("AntiLag: True\nMinimalRendering: True\n", "minimal", "")]
    public void Anti_lag_uses_minimal_rendering_when_the_account_asks_for_it(string? options, string rendering, string updates)
    {
        const string variable = "MIRA_SKUA_DIR";
        var previous = Environment.GetEnvironmentVariable(variable);
        var home = Directory.CreateTempSubdirectory("mira-skua-core-bots-");
        var context = new RunContext("core-bots", null);
        try
        {
            Environment.SetEnvironmentVariable(variable, home.FullName);
            if (options is not null)
                File.WriteAllText(Path.Combine(home.CreateSubdirectory("options").FullName, "CBO_Storage(hero).txt"), options);
            var scripts = home.CreateSubdirectory("Scripts").FullName;
            File.WriteAllText(Path.Combine(scripts, "AntiLag.cs"), """
                public class AntiLag
                {
                    public void ScriptMain(IScriptInterface bot)
                    {
                        bot.Options.LagKiller = true;
                        bot.Flash.SetGameObject("stage.frameRate", 10);
                        bot.Options.SetFPS = 60;
                        bot.Options.LagKiller = false;
                    }
                }
                """);
            var compiled = Compiler.Compile(scripts, Path.Combine(home.FullName, "cache"), "AntiLag.cs");
            var game = new Offline((key, request) =>
            {
                switch (key)
                {
                    case "flash.getGameObjectS:loginInfo.strUsername":
                        return "\"Hero\"";
                    case "settings.update":
                        rendering = (string?)request["rendering"] ?? rendering;
                        break;
                }
                return key.StartsWith("settings.", StringComparison.Ordinal) ? new JsonObject { ["rendering"] = rendering } : null;
            });

            var start = new Start(1, compiled["assembly"]!.ToString(), null, "AntiLag", "AntiLag.cs", "{}"u8.ToArray());
            Assert.Equal(Outcome.Completed, context.Runner().Run(start, game));

            Assert.Equal(updates, string.Join('|', game.Calls
                .Where(call => (string?)call["domain"] == "settings" && (string?)call["op"] == "update")
                .Select(call =>
                {
                    call.Remove("domain");
                    call.Remove("op");
                    return call.ToJsonString();
                })));
            Assert.DoesNotContain(game.Calls, call => (string?)call["function"] == "flash.setGameObject");
        }
        finally
        {
            context.Unload();
            Environment.SetEnvironmentVariable(variable, previous);
            home.Delete(recursive: true);
        }
    }
}
