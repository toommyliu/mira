using System.Reflection;

namespace Skua.Core.Models;

public static class ClientFileSources
{
    private static readonly string Home = Environment.GetEnvironmentVariable("MIRA_SKUA_DIR")
        ?? throw new InvalidOperationException("MIRA_SKUA_DIR isn't set.");
    private static readonly string Package = Path.Join(Home, "Scripts");

    private static string InHome(string name) => Path.Join(Home, name);
    private static string InPackage(string name) => Path.Join(Package, name);

    public static string SkuaDIR => Home;
    public static string SkuaOptionsDIR { get; } = InHome("options");
    public static string SkuaQuestsFile { get; } = InHome("QuestData.json");
    public static string SkuaSettingsDIR { get; } = InHome("Skua.settings.json");
    public static string SkuaScriptsCommitFile { get; } = InHome("scripts-commit.txt");
    public static string SkuaPluginsDIR { get; } = InHome("plugins");
    public static string SkuaThemesDIR { get; } = InHome("themes");

    public static string SkuaScriptsDIR => Package;
    public static string SkuaAdvancedSkillsFile { get; } = InPackage("Skills/AdvancedSkills.json");
    public static string SkuaJunkItemsFile { get; } = InPackage("JunkItems.json");

    public static string AssemblyVersion { get; } =
        (Assembly.GetEntryAssembly()?.GetName().Version ?? new Version(0, 0, 0, 0)).ToString();
}
