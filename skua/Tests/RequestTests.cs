using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

namespace Mira.Skua.Tests;

public class RequestTests
{
    [Fact]
    public void Clearing_and_restoring_an_empty_setting_keeps_explicit_nulls()
    {
        var game = new Offline(new Dictionary<string, JsonNode?>
        {
            ["settings.get"] = JsonNode.Parse("""{"customName": null, "hidePlayers": true}"""),
        });
        var options = (Bot.Members.Options)game.Bot().Options;
        options.CustomName = "Hero";
        options.CustomName = "";
        options.Restore(TestContext.Current.CancellationToken);

        var writes = game.Calls.Where(call => (string?)call["op"] == "update").ToArray();
        Assert.Equal(3, writes.Length);
        Assert.Equal("Hero", (string?)writes[0]["customName"]);
        Assert.All(writes.Skip(1), write =>
        {
            Assert.True(write.ContainsKey("customName"));
            Assert.Null(write["customName"]);
            Assert.False(write.ContainsKey("hidePlayers"));
        });
    }

    [Fact]
    public void Built_in_members_use_generated_requests()
    {
        static string BotSources([CallerFilePath] string file = "") => Path.Combine(Path.GetDirectoryName(file)!, "..", "Bot");

        var folder = BotSources();
        var cancel = TestContext.Current.CancellationToken;
        foreach (var file in Directory.EnumerateFiles(folder, "*.cs", SearchOption.AllDirectories))
        {
            var source = Path.GetRelativePath(folder, file);
            if (source is "Flash.cs" or "Game.cs" or "Requests.g.cs" || source.Split(Path.DirectorySeparatorChar)[0] is "obj" or "bin")
                continue;
            var tree = CSharpSyntaxTree.ParseText(File.ReadAllText(file), path: file, cancellationToken: cancel);
            foreach (var name in tree.GetRoot(cancel).DescendantNodes().OfType<SimpleNameSyntax>())
            {
                // Paths.Call invokes a game method through IFlashUtil.CallGameFunction.
                if (name.Identifier.ValueText == "Call" && name.Parent is MemberAccessExpressionSyntax
                    { Expression: IdentifierNameSyntax { Identifier.ValueText: "paths" } })
                    continue;
                if (name.Identifier.ValueText is "Call" or "FromFlash" or "SkuaCall")
                    Assert.Fail($"Use a generated request at {name.GetLocation().GetLineSpan()}.");
            }
        }
    }
}
