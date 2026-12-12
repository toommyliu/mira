using System.Collections.Immutable;

namespace Skua.Core.Interfaces;

public interface IOption
{
    string Category { get; set; }
    string Name { get; }
    string DisplayName { get; }
    string Description { get; }
    object? DefaultValue { get; }
    bool Transient { get; }
    Type Type { get; }
}

public interface IScriptOptionContainer : IOptionContainer
{
    string Storage { get; set; }
}

public interface IOptionContainer
{
    List<IOption> Options { get; }
    Dictionary<string, List<IOption>> MultipleOptions { get; }
    Dictionary<IOption, string> OptionValues { get; }
    List<string> ResetOptions { get; }
    string OptionsFile { get; set; }

    T? Get<T>(string name) where T : IConvertible;
    T? Get<T>(string category, string name) where T : IConvertible;
    T? Get<T>(IOption? option) where T : IConvertible;
    string GetDirect(IOption? option);

    void Set(string name, object value);
    void Set(string category, string name, object value);
    void Set<T>(IOption? option, T value);
    void SetDefaults();

    void Load();
    void Save();
    void Configure();
}

public interface IOptionDictionary
{
    ImmutableDictionary<string, Func<object>> OptionDictionary { get; }
}
