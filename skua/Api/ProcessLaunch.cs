using System.Diagnostics;

namespace Skua.Core.Utils;

public static class ProcessLaunch
{
    public static void Skip() { }

    public static bool SkipProcessStart(this Process? process) => false;
}
