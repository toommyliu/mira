using System.Globalization;
using System.Text;
using System.Text.Json.Nodes;
using Mira.Skua.Bot;
using Mira.Skua.Protocol;
using Skua.Core.Options;
using Skua.Core.ViewModels;

namespace Mira.Skua.Tests;

public class ScriptOptionsAndDialogsTests
{
    [Fact]
    public void Fractional_options_round_trip_in_regions_with_a_decimal_comma()
    {
        var previous = CultureInfo.CurrentCulture;
        try
        {
            CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("de-DE");
            var options = new ScriptOptions([]);
            options.Options.Add(new Option<double>("Delay", "", "", 0.5));
            options.SetDefaults();
            Assert.Equal(0.5, options.Get<double>("Delay"));
            options.Set("Delay", 0.25);
            Assert.Equal(0.25, options.Get<double>("Delay"));
        }
        finally
        {
            CultureInfo.CurrentCulture = previous;
        }
    }

    [Fact]
    public void Saved_options_restore_mixed_defaults_and_case_sensitive_keys()
    {
        const string source = """"
            public class Trip
            {
                const string Saved = """
                    [
                      {"$type":"Skua.Core.Options.Option`1[[System.Int32, System.Private.CoreLib]], Skua.Core","Name":"Stops","DefaultValue":4},
                      {"$type":"Skua.Core.Options.Option`1[[System.Boolean, System.Private.CoreLib]], Skua.Core","Name":"stops","DefaultValue":true},
                      {"$type":"Skua.Core.Options.Option`1[[System.String, System.Private.CoreLib]], Skua.Core","Name":"Note","DefaultValue":"Mt Ash","Transient":true},
                      {"$type":"Skua.Core.Options.Option`1[[Skua.Core.Models.HuntPriorities, Skua.Core.Models]], Skua.Core","Name":"Priority","DefaultValue":6}
                    ]
                    """;
                public List<IOption> Options = JsonConvert.DeserializeObject<List<IOption>>(Saved,
                    new JsonSerializerSettings { TypeNameHandling = TypeNameHandling.Auto });

                public void ScriptMain(IScriptInterface bot)
                {
                    IOptionContainer config = bot.Config;
                    config.Set(name: "Stops", value: 7);
                    bot.Log($"{config.Get<int>(name: "Stops")} {config.Get<bool>(name: "stops")} {config.Get<int>(name: "STOPS")}");
                    config.SetDefaults();
                    bot.Log($"{config.GetDirect(option: Options[0])} {config.Get<string>(option: Options[2])} {Options[2].Transient}");
                    bot.Log(((HuntPriorities)Options[3].DefaultValue).ToString());
                    config.Set(option: Options[3], value: HuntPriorities.LowHP);
                    bot.Log(config.Get<HuntPriorities>(category: "Options", name: "Priority").ToString());
                }
            }
            """";

        var (game, fields) = Run(source, "{}");
        Assert.Equal(["integer", "boolean", "text", "select"], fields.Select(field => (string?)field!["kind"]));
        Assert.Equal(["7 True 0", "4 Mt Ash True", "HighHP, Close", "LowHP"], game.Logs.Select(log => log.Text));
    }

    [Fact]
    public void Scripts_can_read_and_clear_the_log_and_recognize_a_cancelled_choice()
    {
        const string source = """
            using Skua.Core.ViewModels;
            using Choice = Skua.Core.Models.DialogResult;

            public class Destination
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    var dialogs = Ioc.Default.GetRequiredService<IDialogService>();
                    var logs = Ioc.Default.GetRequiredService<ILogService>();
                    var input = new InputDialogViewModel("Stops");
                    if (dialogs.ShowDialog(viewModel: input, Title: "Trip") == true)
                        logs.ScriptLog(message: input.DialogTextInput);
                    var saved = logs.GetLogs(logType: LogType.Script);
                    logs.ClearLog(logType: LogType.Script);
                    var choice = dialogs.ShowMessageBox(message: "Go?", caption: "Trip", buttons: ["Go", "Stay"]);
                    var (text, index) = choice;
                    bot.Log($"{saved.Single()} {logs.GetLogs(LogType.Script).Count} {text} {index}");
                    bot.Log($"{choice == Choice.Cancelled} {choice == new Choice(Text: "cancel", Value: -1)}");
                }
            }
            """;

        var (game, _) = Run(source, "{}", "3", null);
        Assert.Equal(["3", "3 0 Cancel -1", "True False"], game.Logs.Select(log => log.Text));
    }

    [Fact]
    public void Unsupported_services_and_aura_monitoring_still_fail_explicitly()
    {
        const string source = """
            using Skua.Core.Interfaces.Services;

            public class Check
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    IAuraMonitorService monitor = bot.AuraMonitor;
                    CheckAccess(() => monitor.EnsureMonitoring());
                    CheckAccess(() => monitor.StartMonitoring(pollIntervalMs: 250));
                    CheckAccess(() => Ioc.Default.GetRequiredService<IFileDialogService>());
                    CheckAccess(() => Ioc.Default.GetRequiredService<IQuestDataLoaderService>());

                    void CheckAccess(Action use)
                    {
                        try { use(); }
                        catch (NotSupportedException error) { bot.Log(error.Message); }
                    }
                }
            }
            """;

        var (game, _) = Run(source, "{}");
        Assert.Equal([
            "Mira doesn't support Bot.AuraMonitor.EnsureMonitoring yet.",
            "Mira doesn't support Bot.AuraMonitor.StartMonitoring yet.",
            "Mira doesn't support Skua's IFileDialogService yet.",
            "Mira doesn't support Skua's IQuestDataLoaderService yet."
        ], game.Logs.Select(log => log.Text));
    }

    [Fact]
    public void Options_keep_the_declared_type_and_use_the_current_display_name()
    {
        var count = new Option<int>(name: "Count", displayName: "", description: "Items", transient: true);
        Assert.Equal("Options", count.Category);
        Assert.Equal("Count", count.ToString());
        Assert.Equal(0, count.DefaultValue);
        Assert.True(count.Transient);
        Assert.Null(new Option<string>("Name", "", "").DefaultValue);
        var flag = new Option<bool>("Enabled", "", "");
        Assert.False(Assert.IsType<bool>(flag.DefaultValue));
        Assert.False(flag.Transient);

        count.Name = "Total";
        Assert.Equal("Total", count.ToString());
        count.DisplayName = " ";
        count.DefaultValue = "12";
        Assert.Equal(" ", count.ToString());
        Assert.Equal(typeof(int), count.Type);
    }

    [Fact]
    public void Described_fields_and_supplied_values_share_the_same_category_keys()
    {
        const string source = """
            public class Plan
            {
                public enum Route { First_Stop, Last_Stop }
                public string OptionsStorage = "itinerary";
                public List<IOption> Options = [
                    new Option<bool>("SkipOption", "", ""),
                    new Option<int>("Count", "Visits", "Number of visits", defaultValue: 2),
                    new Option<string>("Note", "", " ", transient: true)
                ];
                public string[] MultiOptions = ["Return_Trip"];
                public List<IOption> Return_Trip = [
                    new Option<int>("Count", "", ""),
                    new Option<Route>("Start", "Start at", "", Route.First_Stop)
                ];

                public void ScriptMain(IScriptInterface bot)
                {
                    var config = bot.Config;
                    bot.Log($"{config.Storage} {config.Get<bool>("SkipOption")} {config.Get<int>("Count")} {config.Get<string>("Note")}");
                    bot.Log($"{config.Get<int>("Return_Trip", "Count")} {config.Get<Route>(Return_Trip[1])}");
                    config.Set(Return_Trip[0], 7);
                    bot.Log($"{config.GetDirect(Return_Trip[0])} {config.Get<int>("Options", "Count")}");
                    config.SetDefaults();
                    bot.Log($"{config.Get<int>("Count")} {config.Get<int>(Return_Trip[0])} {config.Get<Route>("Return_Trip", "Start")}");
                }
            }
            """;
        var (game, fields) = Run(source, """{"Count":4,"Note":"hello","Return_Trip:Count":5,"Return_Trip:Start":"Last Stop"}""");

        var expected = JsonNode.Parse("""
            [
              {"key":"Count","group":null,"label":"Visits","description":"Number of visits","kind":"integer","default":2},
              {"key":"Note","group":null,"label":"Note","description":null,"kind":"text","default":null},
              {"key":"Return_Trip:Count","group":"Return Trip","label":"Count","description":null,"kind":"integer","default":0},
              {"key":"Return_Trip:Start","group":"Return Trip","label":"Start at","description":null,"kind":"select","default":"First Stop","options":["First Stop","Last Stop"]}
            ]
            """);
        Assert.True(JsonNode.DeepEquals(expected, fields), fields.ToJsonString());
        Assert.Equal(["itinerary True 4 hello", "5 Last_Stop", "7 4", "2 0 First_Stop"], game.Logs.Select(log => log.Text));
        Assert.Empty(game.Asks);
    }

    [Fact]
    public void Custom_scripts_can_find_option_and_dialog_types_by_assembly_name()
    {
        const string source = """
            using Skua.Core.ViewModels;

            public class Lookup
            {
                private static readonly Type OptionType =
                    Type.GetType("Skua.Core.Options.Option`1, Skua.Core", true).MakeGenericType(typeof(int));
                public List<IOption> Options = [
                    (IOption)Activator.CreateInstance(OptionType, "Count", "Count", "", 3, false)
                ];

                public void ScriptMain(IScriptInterface bot)
                {
                    var prompt = Type.GetType("Skua.Core.ViewModels.InputDialogViewModel, Skua.Core", true);
                    var dialog = Type.GetType("Skua.Core.ViewModels.DialogViewModelBase, Skua.Core", true);
                    if (prompt == typeof(InputDialogViewModel) && dialog == prompt.BaseType)
                        bot.Log(bot.Config.Get<int>("Count").ToString());
                }
            }
            """;
        var (game, fields) = Run(source, "{}");
        Assert.Equal(3, Assert.Single(fields)!["default"]!.GetValue<int>());
        Assert.Equal("3", Assert.Single(game.Logs).Text);
    }

    [Fact]
    public void Message_boxes_return_the_selected_button_and_distinguish_no_from_cancel()
    {
        const string source = """
            public class Trip
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    void Ask(MessageBoxButtons buttons, int count)
                    {
                        for (var i = 0; i < count; i++)
                            bot.Log(MessageBox.Show("Join failed.", "Trip", buttons).ToString());
                    }
                    Ask(MessageBoxButtons.RetryCancel, 2);
                    Ask(MessageBoxButtons.AbortRetryIgnore, 4);
                    Ask(MessageBoxButtons.YesNoCancel, 4);
                }
            }
            """;

        var (game, _) = Run(source, "{}", true, false, 0, 1, 2, null, 0, 1, 2, null);

        Assert.Equal(["Retry", "Cancel", "Abort", "Retry", "Ignore", "Abort", "Yes", "No", "Cancel", "Cancel"], game.Logs.Select(log => log.Text));
        Assert.Equal("Retry", (string?)game.Asks.First()["confirm"]);
        Assert.Equal(["Abort", "Retry", "Ignore"], game.Asks.ElementAt(2)["choices"]!.AsArray().Select(choice => (string?)choice));
        Assert.Equal(["Yes", "No", "Cancel"], game.Asks.Last()["choices"]!.AsArray().Select(choice => (string?)choice));
    }

    [Fact]
    public void Dialog_overloads_distinguish_omitted_and_explicit_numeric_mode()
    {
        InputDialogViewModel[] inputs = [
            new("A"), new("B", "Hint"), new("C", "Hint", "Units"),
            new("D", true), new("E", "Hint", false), new("F", "Hint", "Units", false)
        ];
        Assert.Equal([
            ("A", "", "Quantity", true), ("B", "Hint", "Quantity", true), ("C", "Hint", "Units", true),
            ("D", "", "", true), ("E", "Hint", "", false), ("F", "Hint", "Units", false)
        ], inputs.Select(input => (input.Title, input.DialogHint, input.TextBoxHint, input.NumberOnly)));
        Assert.All(inputs, input => Assert.Equal("", input.DialogTextInput));
    }

    [Fact]
    public void Prompts_retry_invalid_numbers_trim_answers_and_preserve_text_on_cancel()
    {
        const string source = """
            using Skua.Core.ViewModels;

            public class Booking
            {
                public void ScriptMain(IScriptInterface bot)
                {
                    var service = Ioc.Default.GetRequiredService<IDialogService>();
                    var seats = new InputDialogViewModel("Seats", "How many?", numericInputOnly: true) { DialogTextInput = "1" };
                    seats.PropertyChanged += (_, e) => bot.Log($"{e.PropertyName}={seats.DialogTextInput}");
                    bot.Log($"{service.ShowDialog(seats)} {seats.DialogTextInput}");
                    var note = new InputDialogViewModel(title: "Note", dialogHint: "", textBoxHint: "Message", numericInputOnly: false);
                    bot.Log($"{service.ShowDialog(note)} {note.DialogTextInput}");
                    bot.Log($"{service.ShowDialog(note, input => bot.Log(input.DialogTextInput))} {note.DialogTextInput}");
                }
            }
            """;
        var (game, _) = Run(source, "{}", " nope ", " 42 ", " hello ", null);

        Assert.Equal([
            ("prompt", "Seats", "How many?", "1"), ("prompt", "Seats", "How many?", "nope"),
            ("prompt", "Note", "Message", ""), ("prompt", "Note", "Message", "hello")
        ], game.Asks.Select(ask => ((string?)ask["op"], (string?)ask["title"], (string?)ask["message"], (string?)ask["default"])));
        Assert.Equal(["DialogTextInput=nope", "DialogTextInput=42", "True 42", "True hello", "hello", "False hello"],
            game.Logs.Select(log => log.Text));
    }

    private static (Offline Game, JsonArray Fields) Run(string source, string options, params JsonNode?[] answers)
    {
        var root = Directory.CreateTempSubdirectory("mira-skua-options-");
        var context = new RunContext("test-options", null);
        try
        {
            var scripts = Directory.CreateDirectory(Path.Combine(root.FullName, "Scripts")).FullName;
            File.WriteAllText(Path.Combine(scripts, "Test.cs"), source);
            var compiled = Compiler.Compile(scripts, Path.Combine(root.FullName, "cache"), "Test.cs");
            var start = new Start(1, compiled["assembly"]!.ToString(), null, compiled["class"]!.ToString(),
                "Test.cs", Encoding.UTF8.GetBytes(options));
            var replies = new Queue<JsonNode?>(answers);
            var game = new Offline() { Answer = _ => replies.Dequeue() };

            Assert.Equal(Outcome.Completed, context.Runner().Run(start, game));
            return (game, compiled["options"]!["fields"]!.AsArray());
        }
        finally
        {
            context.Unload();
            root.Delete(recursive: true);
        }
    }
}
