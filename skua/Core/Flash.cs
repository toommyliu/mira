using System.Collections;
using Newtonsoft.Json;
using Skua.Core.Interfaces;

namespace Skua.Core.Flash;

public class FlashObject<T>(int id, IFlashUtil flashUtil) : IFlashObject<T>
{
    public int ID { get; private set; } = id;
    public IFlashUtil FlashUtil { get; init; } = flashUtil;

    public T? Value
    {
        get
        {
            try
            {
                var json = FlashUtil.Call("lnkGetValue", ID);
                return JsonConvert.DeserializeObject<T>(json!);
            }
            catch
            {
                return default;
            }
        }
        set => FlashUtil.Call("lnkSetValue", ID, value!);
    }

    public IFlashObject<T> Create(string path) =>
        new FlashObject<T>(FlashUtil.Call<int>("lnkCreate", path), FlashUtil);

    public IFlashArray<T> ToArray() => new FlashArray<T>(ID, FlashUtil);
    public void ClearChild(string path) => FlashUtil.Call("lnkDeleteChild", ID, path);
    public void Dispose() => FlashUtil.Call("lnkDestroy", ID);

    public IFlashObject<R> GetChild<R>(string path) =>
        new FlashObject<R>(FlashUtil.Call<int>("lnkGetChild", ID, path), FlashUtil);
}

public class FlashArray<T>(int id, IFlashUtil flashUtil)
    : FlashObject<T[]>(id, flashUtil), IFlashArray<T>, IEnumerable<FlashObject<T>>
{
    public void Set(int index, T value) => FlashUtil.Call("lnkSetArray", ID, index, value!);
    public IFlashObject<T> Get(int index) => Item(index);

    private FlashObject<T> Item(int index) => new(FlashUtil.Call<int>("lnkGetArray", ID, index), FlashUtil);

    IEnumerator IEnumerable.GetEnumerator() => new Cursor(this);
    IEnumerator<FlashObject<T>> IEnumerable<FlashObject<T>>.GetEnumerator() => new Cursor(this);

    private sealed class Cursor(FlashArray<T> rows) : IEnumerator<FlashObject<T>>
    {
        private readonly IFlashObject<int> length = rows.GetChild<int>("length");
        private FlashObject<T>? item;
        private int next;

        public FlashObject<T> Current => item!;
        object IEnumerator.Current => Current;

        public bool MoveNext()
        {
            if (next >= length.Value)
                return false;

            item?.Dispose();
            item = rows.Item(next);
            next++;
            return true;
        }

        public void Reset()
        {
            item?.Dispose();
            item = null;
            next = 0;
        }

        public void Dispose()
        {
            try
            {
                Reset();
            }
            finally
            {
                length.Dispose();
            }
        }
    }
}
