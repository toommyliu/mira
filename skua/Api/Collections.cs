namespace Skua.Core.Utils;

public delegate void Consumer<T>(T arg);

public static class EnumerableExtensions
{
    public static bool Contains<T>(this IEnumerable<T> enumerable, Predicate<T> pred)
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

    public static IList<T> Swap<T>(this IList<T> list, int indexA, int indexB)
    {
        (list[indexB], list[indexA]) = (list[indexA], list[indexB]);
        return list;
    }

    public static IEnumerable<Tuple<T, T>> PairUp<T>(this IEnumerable<T> list)
    {
        using var items = list.GetEnumerator();
        while (items.MoveNext())
        {
            var first = items.Current;
            yield return new(first, items.MoveNext() ? items.Current : default!);
        }
    }
}
