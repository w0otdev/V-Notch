using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using VNotch.Interop;
using VNotch.Services;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

public sealed class NativeServiceContractTests(ITestOutputHelper output)
{
    private static bool IsVNotchRustLibrary(string? name) =>
        string.Equals(name, NativeAbi.RustLibraryName, StringComparison.OrdinalIgnoreCase) ||
        string.Equals(name, "vnotch_rust", StringComparison.OrdinalIgnoreCase);

    [Fact]
    public void EveryApplicationNativeImportHasAnExportInTheShippedLibrary()
    {
        var methods = typeof(ServiceConfigurator).Assembly.GetTypes()
            .SelectMany(type => type.GetMethods(BindingFlags.Static | BindingFlags.Instance |
                BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
            .ToArray();

        var legacyDllImports = methods
            .SelectMany(method =>
            {
                if (method.IsDefined(typeof(LibraryImportAttribute), inherit: false) ||
                    method.IsDefined(typeof(System.Runtime.CompilerServices.CompilerGeneratedAttribute), inherit: false))
                {
                    return Array.Empty<string>();
                }

                var legacy = method.GetCustomAttribute<DllImportAttribute>();
                return legacy is not null && IsVNotchRustLibrary(legacy.Value)
                    ? new[] { $"{method.DeclaringType?.FullName}.{method.Name}" }
                    : Array.Empty<string>();
            })
            .Distinct(StringComparer.Ordinal)
            .Order()
            .ToArray();
        Assert.True(legacyDllImports.Length == 0, "Legacy [DllImport] remains for vnotch_rust: " + string.Join(", ", legacyDllImports));

        var imports = methods
            .SelectMany(method =>
            {
                var generated = method.GetCustomAttribute<LibraryImportAttribute>();
                return generated != null && IsVNotchRustLibrary(generated.LibraryName)
                    ? new[] { generated.EntryPoint ?? method.Name }
                    : Array.Empty<string>();
            })
            .Distinct(StringComparer.Ordinal)
            .Order()
            .ToArray();
        Assert.NotEmpty(imports);
        nint handle = NativeLibrary.Load(Path.Combine(AppContext.BaseDirectory, NativeAbi.RustLibraryName));
        try
        {
            var missing = imports.Where(name => !NativeLibrary.TryGetExport(handle, name, out _)).ToArray();
            output.WriteLine($"Checked {imports.Length} distinct native entry points from the application assembly.");
            Assert.True(missing.Length == 0, "Missing native entry points: " + string.Join(", ", missing));
        }
        finally { NativeLibrary.Free(handle); }
    }
}
