using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;
using Skua.Core.Interfaces;

namespace Mira.Skua.Tests;

public class RequestTests
{
    [Fact]
    public void Ultra_boss_counter_changes_last_only_for_the_run()
    {
        var game = new Offline();
        var helper = game.Bot().UltraBossHelper;
        helper.DisableCounterAttack();
        helper.EnableCounterAttack();

        Assert.Equal([false, true], game.Calls.Select(call => (bool)call["antiCounter"]!));
        Assert.All(game.Calls, call => Assert.True((bool?)call["temporary"]));
    }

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
        var assembly = typeof(Bot.MiraBot).Assembly;
        var references = assembly.GetReferencedAssemblies().Select(Assembly.Load).Append(typeof(object).Assembly)
            .Select(dependency => MetadataReference.CreateFromFile(dependency.Location));
        var sources = Directory.EnumerateFiles(folder, "*.cs", SearchOption.AllDirectories)
            .Select(file => Path.GetRelativePath(folder, file))
            .Where(file => file.Split(Path.DirectorySeparatorChar)[0] is not ("obj" or "bin"))
            .Select(file => CSharpSyntaxTree.ParseText(File.ReadAllText(Path.Combine(folder, file)), path: file, cancellationToken: cancel));
        var usings = CSharpSyntaxTree.ParseText("""
            global using System;
            global using System.Collections.Generic;
            global using System.Linq;
            global using System.Threading;
            global using System.Threading.Tasks;
            """, cancellationToken: cancel);
        var bot = CSharpCompilation.Create(assembly.GetName().Name, sources.Append(usings), references);
        var gateways = new[] { typeof(IFlashUtil), typeof(Bot.Flash), typeof(Bot.Request), typeof(Protocol.IConnection) }
            .Select(type => type.FullName).ToHashSet();
        foreach (var tree in bot.SyntaxTrees)
        {
            if (tree.FilePath is "Flash.cs" or "Game.cs" or "Requests.g.cs")
                continue;
            var model = bot.GetSemanticModel(tree);
            foreach (var name in tree.GetRoot(cancel).DescendantNodes().OfType<SimpleNameSyntax>())
            {
                if (name.Identifier.ValueText is not (nameof(IFlashUtil.Call) or nameof(Bot.Request.FromFlash) or "SkuaCall"))
                    continue;
                var owner = model.GetSymbolInfo(name, cancel).Symbol?.ContainingType?.ToDisplayString();
                if (gateways.Contains(owner))
                    Assert.Fail($"Use a generated request at {name.GetLocation().GetLineSpan()}.");
            }
        }
    }
}
