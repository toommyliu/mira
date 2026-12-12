namespace Skua.Core.Utils;

public delegate void Consumer<T>(T arg);

public static class EnumerableExtensions
{
    public static bool Contains<T>(this IEnumerable<T>? enumerable, Predicate<T> pred)
    {
        foreach (var item in enumerable ?? [])
            if (item is not null && pred(item))
                return true;
        return false;
    }

    public static void ForEach<T>(this IEnumerable<T> enumerable, Consumer<T> func)
    {
        foreach (var item in enumerable)
            func(item);
    }
}

public static class StringUtils
{
    public static string JoinWithPipeCharacter(this IEnumerable<string> items) => items.Join('|');

    public static string Join(this IEnumerable<string> items, char separator) => string.Join(separator, items);
    public static string Join(this IEnumerable<string> items, string? separator) => string.Join(separator, items);
    public static string Join(this string[] items, char separator) => string.Join(separator, items);
    public static string Join(this string[] items, string? separator) => string.Join(separator, items);
}
