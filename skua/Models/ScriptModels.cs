namespace Skua.Core.Models;

public record DialogResult(string Text, int Value)
{
    public static DialogResult Cancelled { get; } = new(Text: "Cancel", Value: -1);
}

public enum LogType
{
    Debug = 0,
    Script = 1,
    Flash = 2,
}

public class MessageInfo(string content)
{
    public string Content { get; set; } = content;
    public bool Send { get; set; } = true;
}

public class ScriptCompileException(string? message, string compiledScript) : Exception(message)
{
    public string CompiledScript { get; } = compiledScript;
}

public class ScriptVersionException(
    string requiredVersion, string currentVersion, string updateUrl = "https://github.com/auqw/Skua/releases")
    : ScriptCompileException($"""
        This script requires Skua {requiredVersion} or higher.
        Your current version is {currentVersion}.
        Please update Skua to run this script.
        """, "")
{
    public string RequiredVersion { get; } = requiredVersion;
    public string CurrentVersion { get; } = currentVersion;
    public string UpdateUrl { get; } = updateUrl;
}
