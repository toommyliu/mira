namespace Skua.Core.Utils;

public static class ReflectUtils
{
    public static object? GetDefaultValue(this Type type) =>
        type is { IsValueType: true } && type != typeof(void) ? Activator.CreateInstance(type) : null;
}
