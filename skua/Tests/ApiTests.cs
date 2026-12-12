using Mira.Skua.Protocol;
using Skua.Core.Utils;

namespace Mira.Skua.Tests;

[CollectionDefinition(DisableParallelization = true)]
public sealed class ScriptEnvironment;

[Collection<ScriptEnvironment>]
public class ApiTests
{
    [Fact]
    public void A_predicate_search_skips_missing_items_and_stops_at_the_first_match()
    {
        static IEnumerable<string?> Items()
        {
            yield return null;
            yield return "ore";
            yield return "gem";
            throw new InvalidOperationException("Read past the match.");
        }

        Assert.True(Items().Contains(pred: item => item!.Equals("gem")));
        Assert.False(EnumerableExtensions.Contains<int>(null!, value => true));
        Assert.False(new[] { 1, 2 }.Contains(value => value > 2));
    }

    [Fact]
    public void ForEach_delivers_items_in_order_until_the_consumer_fails()
    {
        var seen = new List<int>();
        Consumer<int> record = value =>
        {
            seen.Add(value);
            if (value == 2)
                throw new OperationCanceledException();
        };

        Assert.Throws<OperationCanceledException>(() => Enumerable.Range(1, 4).ForEach(func: record));
        Assert.Equal([1, 2], seen);
    }

    [Fact]
    public void Joining_names_preserves_empty_slots_and_whitespace()
    {
        string[] names = ["Gold", "", " Silver ", "Gold"];
        Assert.Equal("Gold,, Silver ,Gold", names.Join(separator: ','));
        Assert.Equal("Gold /  /  Silver  / Gold", names.Join(" / "));
        Assert.Equal("Gold|| Silver |Gold", names.AsEnumerable().JoinWithPipeCharacter());
        Assert.Empty(Array.Empty<string>().JoinWithPipeCharacter());
    }

    [Fact]
    public void Compiled_scripts_resolve_files_from_the_home_of_each_run()
    {
        const string variable = "MIRA_SKUA_DIR";
        var previous = Environment.GetEnvironmentVariable(variable);
        var root = Directory.CreateTempSubdirectory("mira-skua-files-");
        try
        {
            var local = Directory.CreateDirectory(Path.Combine(root.FullName, "local")).FullName;
            File.WriteAllText(Path.Combine(local, "Paths.cs"), """
                using Skua.Core.Models.GitHub;

                public class Paths
                {
                    public List<IOption> Options = [new Option<string>("home", "Home", "", ClientFileSources.SkuaDIR)];

                    public void ScriptMain(IScriptInterface bot)
                    {
                        string[] paths = [
                            ClientFileSources.SkuaOptionsDIR, ClientFileSources.SkuaQuestsFile,
                            new ScriptInfo { FilePath = "Local.cs" }.LocalFile,
                            ClientFileSources.SkuaAdvancedSkillsFile, ClientFileSources.SkuaJunkItemsFile
                        ];
                        bot.Log(paths.Join('|'));
                    }
                }
                """);
            Environment.SetEnvironmentVariable(variable, local);
            var compiled = Compiler.Compile(local, Path.Combine(root.FullName, "cache"), "Paths.cs");
            Assert.Equal(local, compiled["options"]!["fields"]![0]!["default"]!.ToString());

            var home = Path.Combine(root.FullName, "Mira home");
            Environment.SetEnvironmentVariable(variable, home);
            var start = new Start(1, compiled["assembly"]!.ToString(), null, "Paths", "Paths.cs", "{}"u8.ToArray());
            var game = new Offline();
            var context = new RunContext("paths", null);
            try
            {
                Assert.Equal(Outcome.Completed, context.Runner().Run(start, game));
            }
            finally
            {
                context.Unload();
            }

            Assert.Contains(game.Logs, log => log.Text ==
                $"{home}/options|{home}/QuestData.json|{home}/Scripts/Local.cs|{home}/Scripts/Skills/AdvancedSkills.json|{home}/Scripts/JunkItems.json");
            Assert.False(Directory.Exists(home));
        }
        finally
        {
            Environment.SetEnvironmentVariable(variable, previous);
            root.Delete(recursive: true);
        }
    }
}
