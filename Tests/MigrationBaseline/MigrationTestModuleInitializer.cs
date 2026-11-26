using System.Runtime.CompilerServices;
using VNotch.Interop;

namespace VNotch.Tests.MigrationBaseline;

internal static class MigrationTestModuleInitializer
{
#pragma warning disable CA2255 // Registers the test assembly's native DLL import resolver before any P/Invoke executes.
    [ModuleInitializer]
    internal static void Initialize() =>
        NativeAbi.RegisterAssembly(typeof(MigrationTestModuleInitializer).Assembly);
#pragma warning restore CA2255
}
