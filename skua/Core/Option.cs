using Skua.Core.Interfaces;

namespace Skua.Core.Options;

public class Option<T>(string name, string displayName, string description, T? defaultValue = default, bool transient = false)
    : IOption where T : IConvertible
{
    public string Category { get; set; } = "Options";
    public string Name { get; set; } = name;
    public string DisplayName { get; set; } = displayName;
    public string Description { get; set; } = description;
    public object? DefaultValue { get; set; } = defaultValue;
    public bool Transient { get; set; } = transient;
    public Type Type => typeof(T);

    public override string ToString() => string.IsNullOrEmpty(DisplayName) ? Name : DisplayName;
}
