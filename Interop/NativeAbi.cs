using System.Collections.Concurrent;
using System.IO;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace VNotch.Interop;

// One resolver gates all host imports, including legacy declarations in partial services.
// Registration is cheap: the DLL is loaded and checked only on its first actual import.
internal static class NativeAbi
{
    internal const string LibraryName = "VNotch.Native.dll";
    internal const string RustLibraryName = "vnotch_rust.dll";
    private const string ShortLibraryName = "VNotch.Native";
    private const string ShortRustLibraryName = "vnotch_rust";
    private const string BackendEnvVar = "VNOTCH_BACKEND";
    private const uint AbiMajorVersion = 2;
    private const uint AbiMinMinorVersion = 1;
    private const uint AbiRegistryHandleVersion = 1;
    private const uint AbiStatusVersion = 1;
    private const uint RustBackendId = 2;

    private static readonly ConcurrentDictionary<Assembly, byte> _registeredAssemblies = new();
    private static readonly Lazy<nint> _rustModule = new(
        () => LoadCheckedModule(Path.Combine(AppContext.BaseDirectory, RustLibraryName)),
        LazyThreadSafetyMode.ExecutionAndPublication);
    private static readonly Lazy<nint> _module = new(LoadCompatibleModule,
        LazyThreadSafetyMode.ExecutionAndPublication);

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    internal struct Info
    {
        internal uint Size, Major, Minor, PointerSize, RegistryHandleVersion, StatusVersion;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct Capabilities
    {
        internal uint Size;
        internal uint BackendId;
        internal uint AbiMinor;
        internal byte Avx2Supported;
        internal byte Pad0;
        internal byte Pad1;
        internal byte Pad2;
        internal ulong GitShaU64;
    }

#pragma warning disable CA2255 // The host owns its single assembly-wide native resolver.
    [ModuleInitializer]
    internal static void Register() => RegisterAssembly(typeof(NativeAbi).Assembly);
#pragma warning restore CA2255

    internal static void RegisterAssembly(Assembly assembly)
    {
        ArgumentNullException.ThrowIfNull(assembly);
        if (_registeredAssemblies.TryAdd(assembly, 0))
        {
            NativeLibrary.SetDllImportResolver(assembly, Resolve);
        }
    }

    internal static string ResolveLibraryFileName()
    {
        string? backend = Environment.GetEnvironmentVariable(BackendEnvVar);
        return string.Equals(backend?.Trim(), "rust", StringComparison.OrdinalIgnoreCase)
            ? RustLibraryName
            : LibraryName;
    }

    private static nint Resolve(string name, Assembly assembly, DllImportSearchPath? searchPath)
    {
        if (string.Equals(name, RustLibraryName, StringComparison.OrdinalIgnoreCase) ||
            string.Equals(name, ShortRustLibraryName, StringComparison.OrdinalIgnoreCase))
        {
            return _rustModule.Value;
        }

        return string.Equals(name, LibraryName, StringComparison.OrdinalIgnoreCase) ||
            string.Equals(name, ShortLibraryName, StringComparison.OrdinalIgnoreCase)
            ? _module.Value
            : 0;
    }

    private static nint LoadCompatibleModule()
    {
        string fileName = ResolveLibraryFileName();
        return string.Equals(fileName, RustLibraryName, StringComparison.OrdinalIgnoreCase)
            ? _rustModule.Value
            : LoadCheckedModule(Path.Combine(AppContext.BaseDirectory, fileName));
    }

    internal static unsafe nint LoadCheckedModule(string path)
    {
        const DllImportSearchPath searchFlags =
            DllImportSearchPath.UseDllDirectoryForDependencies |
            DllImportSearchPath.System32 |
            DllImportSearchPath.ApplicationDirectory;
        string fileName = Path.GetFileName(path);
        nint module = NativeLibrary.Load(path, typeof(NativeAbi).Assembly, searchFlags);
        try
        {
            if (!NativeLibrary.TryGetExport(module, "vn_abi_query", out nint address))
            {
                throw new BadImageFormatException(
                    $"{fileName} has no ABI descriptor. Rebuild or reinstall the matching native library.");
            }

            var query = (delegate* unmanaged[Stdcall]<uint, Info*, int>)address;
            Info info = default;
            NativeResult.RequireSuccess(query((uint)sizeof(Info), &info), "vn_abi_query");
            Validate(info, fileName);

            if (string.Equals(fileName, RustLibraryName, StringComparison.OrdinalIgnoreCase))
            {
                ValidateRustCapabilities(module, fileName);
            }

            return module; // Retained for the process lifetime; imports and handles depend on it.
        }
        catch
        {
            NativeLibrary.Free(module);
            throw;
        }
    }

    internal static void Validate(Info info, string libraryName = LibraryName)
    {
        string displayName = string.IsNullOrWhiteSpace(libraryName) ? LibraryName : libraryName;
        if (info.Size != Marshal.SizeOf<Info>() || info.Major != AbiMajorVersion || info.Minor < AbiMinMinorVersion ||
            info.PointerSize != (uint)IntPtr.Size || info.RegistryHandleVersion != AbiRegistryHandleVersion ||
            info.StatusVersion != AbiStatusVersion)
        {
            throw new BadImageFormatException(
                $"Incompatible {displayName} ABI {info.Major}.{info.Minor} (size={info.Size}, pointer={info.PointerSize}, handles={info.RegistryHandleVersion}, status={info.StatusVersion}). Expected ABI {AbiMajorVersion}.{AbiMinMinorVersion} or a later {AbiMajorVersion}.x; rebuild or reinstall the matching library.");
        }
    }

    private static unsafe void ValidateRustCapabilities(nint module, string fileName)
    {
        if (!NativeLibrary.TryGetExport(module, "vn_abi_capabilities", out nint capAddress))
        {
            throw new InvalidOperationException(
                $"{fileName} is missing required ABI 2.2 export 'vn_abi_capabilities'. Rebuild or reinstall the matching Rust native library.");
        }

        var queryCaps = (delegate* unmanaged[Stdcall]<Capabilities*, int>)capAddress;
        Capabilities caps = default;
        NativeResult.RequireSuccess(queryCaps(&caps), "vn_abi_capabilities");
        if (caps.Size != (uint)sizeof(Capabilities) || caps.BackendId != RustBackendId)
        {
            throw new InvalidOperationException(
                $"Incompatible {fileName} capabilities (size={caps.Size}, backend_id={caps.BackendId}, abi_minor={caps.AbiMinor}). Expected size={sizeof(Capabilities)} and backend_id={RustBackendId}.");
        }
    }
}
