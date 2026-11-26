using System.IO;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using VNotch.Interop;

namespace VNotch.Tests.MigrationBaseline;

/// <summary>
/// Explicit dual-handle native loader for <c>VNOTCH_BACKEND=dual</c> parity checks without mutating global P/Invoke bindings.
/// </summary>
public sealed class NativeBackendRouter : IDisposable
{
    private const string BackendEnvVar = "VNOTCH_BACKEND";
    private int _disposed;

    public NativeBackendRouter(string? baseDirectory = null)
    {
        string root = string.IsNullOrWhiteSpace(baseDirectory) ? AppContext.BaseDirectory : baseDirectory;
        nint cpp = NativeAbi.LoadCheckedModule(Path.Combine(root, NativeAbi.LibraryName));
        try
        {
            nint rust = NativeAbi.LoadCheckedModule(Path.Combine(root, NativeAbi.RustLibraryName));
            CppModule = cpp;
            RustModule = rust;
        }
        catch
        {
            NativeLibrary.Free(cpp);
            throw;
        }
    }

    public nint CppModule { get; private set; }

    public nint RustModule { get; private set; }

    public static bool IsDualBackendRequested =>
        string.Equals(Environment.GetEnvironmentVariable(BackendEnvVar)?.Trim(), "dual", StringComparison.OrdinalIgnoreCase);

    public nint GetExportPointer(nint module, string symbolName)
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref _disposed) != 0, this);
        ArgumentException.ThrowIfNullOrWhiteSpace(symbolName);
        if (module == 0)
        {
            throw new ArgumentException("Module handle must be non-zero.", nameof(module));
        }

        if (!NativeLibrary.TryGetExport(module, symbolName, out nint address))
        {
            throw new EntryPointNotFoundException($"Native symbol '{symbolName}' was not found in module 0x{module:X}.");
        }

        return address;
    }

    public (nint Cpp, nint Rust) GetExportPointers(string symbolName) =>
        (GetExportPointer(CppModule, symbolName), GetExportPointer(RustModule, symbolName));

    public TDelegate GetExport<TDelegate>(nint module, string symbolName)
        where TDelegate : Delegate =>
        Marshal.GetDelegateForFunctionPointer<TDelegate>(GetExportPointer(module, symbolName));

    public (TDelegate Cpp, TDelegate Rust) GetExports<TDelegate>(string symbolName)
        where TDelegate : Delegate =>
        (GetExport<TDelegate>(CppModule, symbolName), GetExport<TDelegate>(RustModule, symbolName));

    public static void CompareStatus(string module, string export, int cppStatus, int rustStatus)
    {
        if (cppStatus != rustStatus)
        {
            throw new InvalidOperationException(
                $"Dual-backend status mismatch: module={module}, export={export}, cpp_status={cppStatus}, rust_status={rustStatus}.");
        }
    }

    public static void CompareBuffer(string module, string export, ReadOnlySpan<byte> cppBuffer, ReadOnlySpan<byte> rustBuffer)
    {
        if (cppBuffer.Length != rustBuffer.Length)
        {
            throw new InvalidOperationException(
                $"Dual-backend buffer length mismatch: module={module}, export={export}, cpp_len={cppBuffer.Length}, rust_len={rustBuffer.Length}.");
        }

        int diffIndex = cppBuffer.CommonPrefixLength(rustBuffer);
        if (diffIndex < cppBuffer.Length)
        {
            throw new InvalidOperationException(
                $"Dual-backend buffer mismatch: module={module}, export={export}, offset={diffIndex}, cpp=0x{cppBuffer[diffIndex]:X2}, rust=0x{rustBuffer[diffIndex]:X2}.");
        }
    }

    public static void CompareBuffer(
        string module,
        string export,
        ReadOnlySpan<float> cppBuffer,
        ReadOnlySpan<float> rustBuffer,
        float maxAbsTolerance = 0f)
    {
        if (cppBuffer.Length != rustBuffer.Length)
        {
            throw new InvalidOperationException(
                $"Dual-backend float buffer length mismatch: module={module}, export={export}, cpp_len={cppBuffer.Length}, rust_len={rustBuffer.Length}.");
        }

        float maxAbsErr = 0f;
        for (int i = 0; i < cppBuffer.Length; i++)
        {
            float cpp = cppBuffer[i];
            float rust = rustBuffer[i];
            if (cpp == rust || (float.IsNaN(cpp) && float.IsNaN(rust)))
            {
                continue;
            }

            float err = MathF.Abs(cpp - rust);
            if (float.IsNaN(err) || err > maxAbsErr)
            {
                maxAbsErr = err;
            }
        }

        if (float.IsNaN(maxAbsErr) || maxAbsErr > maxAbsTolerance)
        {
            throw new InvalidOperationException(
                $"Dual-backend float buffer mismatch: module={module}, export={export}, max_abs_err={maxAbsErr}, tolerance={maxAbsTolerance}.");
        }
    }

    public static void CompareStruct<T>(
        string module,
        string export,
        in T cppValue,
        in T rustValue,
        Func<T, T, string?>? customCompare = null)
        where T : unmanaged
    {
        if (customCompare is not null)
        {
            string? diff = customCompare(cppValue, rustValue);
            if (diff is not null)
            {
                throw new InvalidOperationException(
                    $"Dual-backend struct mismatch: module={module}, export={export}, diff={diff}.");
            }

            return;
        }

        ReadOnlySpan<byte> cppBytes = MemoryMarshal.AsBytes(MemoryMarshal.CreateReadOnlySpan(ref Unsafe.AsRef(in cppValue), 1));
        ReadOnlySpan<byte> rustBytes = MemoryMarshal.AsBytes(MemoryMarshal.CreateReadOnlySpan(ref Unsafe.AsRef(in rustValue), 1));
        CompareBuffer(module, export, cppBytes, rustBytes);
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0)
        {
            return;
        }

        if (RustModule != 0)
        {
            NativeLibrary.Free(RustModule);
            RustModule = 0;
        }

        if (CppModule != 0)
        {
            NativeLibrary.Free(CppModule);
            CppModule = 0;
        }
    }
}
