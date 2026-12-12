using Mira.Skua.Protocol;
using Skua.Core.Utils;

namespace Mira.Skua.Tests;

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
    public void Numeric_text_uses_ASCII_digits_and_allows_an_empty_result()
    {
        Assert.Equal("012", "ID 0-1.2!９".RemoveLetters());
        Assert.True("012".IsNumber());
        Assert.True("".IsNumber());
        Assert.False("-1".IsNumber());
        Assert.False("１２".IsNumber());
        Assert.Equal("4__2", StringUtils.RemoveLetter.Replace("4ab2", "_"));
        Assert.Throws<ArgumentNullException>(() => StringUtils.IsNumber(text: null!));
    }

    [Fact]
    public void Alphabetical_text_matches_a_whole_ASCII_word_before_an_optional_final_newline()
    {
        Assert.True("Az".IsAlphabetical());
        Assert.True("abc\n".IsAlphabetical());
        Assert.False("".IsAlphabetical());
        Assert.False("two words".IsAlphabetical());
        Assert.False("café".IsAlphabetical());
        Assert.Equal("abc", StringUtils.Alphabetical.Match("abc\n").Value);
    }

    [Fact]
    public void Swap_returns_the_same_list_and_respects_index_and_write_restrictions()
    {
        IList<int> items = [4, 5, 6];
        Assert.Same(items, items.Swap(indexA: 0, indexB: 2));
        Assert.Throws<ArgumentOutOfRangeException>(() => items.Swap(1, 3));
        Assert.Equal([6, 5, 4], items);
        Assert.Throws<NotSupportedException>(() => items.AsReadOnly().Swap(1, 1));
    }

    [Fact]
    public void PairUp_streams_non_overlapping_pairs_and_pads_a_missing_partner()
    {
        static IEnumerable<int> Items()
        {
            yield return 7;
            yield return 8;
            throw new InvalidOperationException("Read past the first pair.");
        }

        Assert.Equal(Tuple.Create(7, 8), Items().PairUp().First());
        Assert.Empty(Array.Empty<int>().PairUp());
        Assert.Equal([Tuple.Create(1, 2), Tuple.Create(3, 0)], Enumerable.Range(1, 3).PairUp());
        Assert.Null(Assert.Single(new[] { "solo" }.PairUp()).Item2);
    }

    [Fact]
    public void Type_defaults_construct_value_types_and_leave_missing_values_null()
    {
        Assert.Equal(0, typeof(int).GetDefaultValue());
        Assert.Equal(42, Assert.IsType<Counter>(typeof(Counter).GetDefaultValue()).Value);
        Assert.Null(typeof(int?).GetDefaultValue());
        Assert.Null(typeof(string).GetDefaultValue());
        Assert.Null(typeof(void).GetDefaultValue());
        Assert.Null(ReflectUtils.GetDefaultValue(type: null!));
    }

    private readonly struct Counter()
    {
        public int Value { get; } = 42;
    }
}

[CollectionDefinition(DisableParallelization = true)]
public sealed class ScriptEnvironment;

[Collection<ScriptEnvironment>]
public class ScriptFilesTests
{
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
