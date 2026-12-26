using System.Diagnostics;

namespace Skua.Core.Utils;

public static class ProcessLaunch
{
    public static Process? Skip() => null;

    public static bool SkipProcessStart(this Process? process) => false;
}
