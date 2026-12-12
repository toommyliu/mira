namespace Skua.Core.Interfaces
{
    public interface ITypeResolver
    {
        Type ResolveType(string fullName, bool throwOnError);
    }

    public interface IActivator
    {
        object CreateInstance(Type type, params object[] args);
    }
}

namespace Skua.WPF
{
    public interface IConverter
    {
        bool TryChangeType(object input, Type conversionType, IFormatProvider provider, out object value);
    }
}
