using System.IO;
using System.Runtime.InteropServices;
using VNotch.Interop;
using Xunit;

namespace VNotch.Tests.MigrationBaseline;

[Trait("Category", "MigrationBaseline")]
public sealed partial class M00_RustAbiHandshakeTests
{
    private const int VnOk = (int)NativeStatus.Ok;
    private const int VnErrInvalidArg = (int)NativeStatus.InvalidArgument;
    private const int VnErrBufferTooSmall = (int)NativeStatus.BufferTooSmall;
    private const uint ExpectedAbiInfoSize = 24;
    private const uint ExpectedCapabilitiesSize = 24;
    private const int ExpectedOwnedBytesSize = 16;
    private const uint ExpectedAbiMajor = 2;
    private const uint ExpectedRustAbiMinor = 2;
    private const uint ExpectedRustBackendId = 2;
    private const int SafeHandleIterations = 1000;

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_abi_query(uint capacity, NativeAbi.Info* info);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static unsafe partial int vn_abi_capabilities(NativeAbi.Capabilities* outCaps);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_free_bytes(nint ptr, uint len);

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_free_string(nint ptr, uint len);

    [Fact]
    public unsafe void RustAbiQuery_ReturnsAbi22AndRejectsInvalidBuffers()
    {
        Assert.Equal((int)ExpectedAbiInfoSize, sizeof(NativeAbi.Info));
        Assert.Equal(VnErrInvalidArg, vn_abi_query(ExpectedAbiInfoSize, null));

        NativeAbi.Info info = new() { Major = 99 };
        Assert.Equal(VnErrBufferTooSmall, vn_abi_query(ExpectedAbiInfoSize - 1, &info));
        Assert.Equal(99u, info.Major);

        Assert.Equal(VnOk, vn_abi_query((uint)sizeof(NativeAbi.Info), &info));
        Assert.Equal(ExpectedAbiInfoSize, info.Size);
        Assert.Equal(ExpectedAbiMajor, info.Major);
        Assert.Equal(ExpectedRustAbiMinor, info.Minor);
        Assert.Equal((uint)IntPtr.Size, info.PointerSize);
        Assert.Equal(1u, info.RegistryHandleVersion);
        Assert.Equal(1u, info.StatusVersion);

        NativeAbi.Validate(info, NativeAbi.RustLibraryName);
    }

    [Fact]
    public unsafe void RustAbiCapabilities_ReturnsBackendId2AndValidatesNullGuard()
    {
        Assert.Equal((int)ExpectedCapabilitiesSize, sizeof(NativeAbi.Capabilities));
        Assert.Equal(VnErrInvalidArg, vn_abi_capabilities(null));

        NativeAbi.Capabilities caps = default;
        Assert.Equal(VnOk, vn_abi_capabilities(&caps));
        Assert.Equal(ExpectedCapabilitiesSize, caps.Size);
        Assert.Equal(ExpectedRustBackendId, caps.BackendId);
        Assert.Equal(ExpectedRustAbiMinor, caps.AbiMinor);

        using var router = new NativeBackendRouter();
        var queryCaps = (delegate* unmanaged[Stdcall]<NativeAbi.Capabilities*, int>)
            router.GetExportPointer(router.RustModule, "vn_abi_capabilities");

        NativeAbi.Capabilities routedCaps = default;
        Assert.Equal(VnOk, queryCaps(&routedCaps));
        Assert.Equal(caps.Size, routedCaps.Size);
        Assert.Equal(caps.BackendId, routedCaps.BackendId);
        Assert.Equal(caps.AbiMinor, routedCaps.AbiMinor);
    }

    [Fact]
    public unsafe void RustFreeBytes_AndOwnedBytesContract_HandleEdgeCasesSafely()
    {
        Assert.Equal(ExpectedOwnedBytesSize, sizeof(VnOwnedBytes));
        Assert.Equal(VnOk, vn_free_bytes(0, 0));
        Assert.Equal(VnErrInvalidArg, vn_free_bytes(0, 1));
        Assert.Equal(VnOk, vn_free_string(0, 0));
        Assert.Equal(VnErrInvalidArg, vn_free_string(0, 1));

        byte dummy = 0;
        Assert.Equal(VnErrInvalidArg, vn_free_bytes((nint)(&dummy), 0));

        using var router = new NativeBackendRouter();
        var freeBytes = (delegate* unmanaged[Stdcall]<nint, uint, int>)
            router.GetExportPointer(router.RustModule, "vn_free_bytes");
        Assert.Equal(VnOk, freeBytes(0, 0));
        Assert.Equal(VnErrInvalidArg, freeBytes(0, 1));

        VnOwnedBytes empty = default;
        Assert.True(empty.AsSpan().IsEmpty);
        empty.Free();
        empty.Free();

        byte[] sample = [1, 2, 3, 4];
        fixed (byte* samplePtr = sample)
        {
            var view = new VnOwnedBytes { Ptr = (nint)samplePtr, Len = (uint)sample.Length };
            Assert.Equal(sample, view.AsSpan().ToArray());
        }
    }

    [Fact]
    public unsafe void DualBackendRouter_ComparesCppAndRustAbiHandshake()
    {
        using var router = new NativeBackendRouter();
        Assert.NotEqual(0, router.CppModule);
        Assert.NotEqual(0, router.RustModule);

        var cppQuery = (delegate* unmanaged[Stdcall]<uint, NativeAbi.Info*, int>)
            router.GetExportPointer(router.CppModule, "vn_abi_query");
        var rustQuery = (delegate* unmanaged[Stdcall]<uint, NativeAbi.Info*, int>)
            router.GetExportPointer(router.RustModule, "vn_abi_query");

        NativeAbi.Info cppInfo = default;
        NativeAbi.Info rustInfo = default;
        int cppStatus = cppQuery((uint)sizeof(NativeAbi.Info), &cppInfo);
        int rustStatus = rustQuery((uint)sizeof(NativeAbi.Info), &rustInfo);

        NativeBackendRouter.CompareStatus("abi", "vn_abi_query", cppStatus, rustStatus);
        Assert.Equal(VnOk, cppStatus);
        Assert.Equal(cppInfo.Size, rustInfo.Size);
        Assert.Equal(cppInfo.Major, rustInfo.Major);
        Assert.True(cppInfo.Minor >= 1);
        Assert.Equal(ExpectedRustAbiMinor, rustInfo.Minor);
        Assert.Equal(cppInfo.PointerSize, rustInfo.PointerSize);
        Assert.Equal(cppInfo.RegistryHandleVersion, rustInfo.RegistryHandleVersion);
        Assert.Equal(cppInfo.StatusVersion, rustInfo.StatusVersion);
    }

    [Fact]
    public void NativeAbiLoader_ReportsAccurateLibraryNameOnErrorPaths()
    {
        nint rustModule = NativeAbi.LoadCheckedModule(
            Path.Combine(AppContext.BaseDirectory, NativeAbi.RustLibraryName));
        try
        {
            Assert.NotEqual(0, rustModule);
        }
        finally
        {
            NativeLibrary.Free(rustModule);
        }

        var invalidAbi = new NativeAbi.Info
        {
            Size = ExpectedAbiInfoSize,
            Major = 1,
            Minor = ExpectedRustAbiMinor,
            PointerSize = (uint)IntPtr.Size,
            RegistryHandleVersion = 1,
            StatusVersion = 1
        };

        BadImageFormatException abiError = Assert.Throws<BadImageFormatException>(
            () => NativeAbi.Validate(invalidAbi, NativeAbi.RustLibraryName));
        Assert.Contains(NativeAbi.RustLibraryName, abiError.Message, StringComparison.Ordinal);

        string kernel32Path = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.System),
            "kernel32.dll");
        BadImageFormatException descriptorError = Assert.Throws<BadImageFormatException>(
            () => NativeAbi.LoadCheckedModule(kernel32Path));
        Assert.Contains("kernel32.dll", descriptorError.Message, StringComparison.OrdinalIgnoreCase);

        Assert.Throws<DllNotFoundException>(
            () => NativeAbi.LoadCheckedModule(Path.Combine(AppContext.BaseDirectory, "missing_vnotch_rust.dll")));
    }

    [Fact]
    public void VNotchSafeHandle_InvalidAndRepeatedDisposal_DoesNotLeak()
    {
        int releaseCount = 0;

        using (var zeroHandle = new TestSafeHandle(0, () => releaseCount++))
        {
            Assert.True(zeroHandle.IsInvalid);
        }

        using (var minusOneHandle = new TestSafeHandle(new nint(-1), () => releaseCount++))
        {
            Assert.True(minusOneHandle.IsInvalid);
        }

        Assert.Equal(0, releaseCount);

        var validHandle = new TestSafeHandle(0x1234, () => releaseCount++);
        Assert.False(validHandle.IsInvalid);
        validHandle.Dispose();
        validHandle.Dispose();
        Assert.True(validHandle.IsClosed);
        Assert.Equal(1, releaseCount);

        releaseCount = 0;
        for (int i = 0; i < SafeHandleIterations; i++)
        {
            using var loopHandle = new TestSafeHandle(i + 1, () => releaseCount++);
            Assert.False(loopHandle.IsInvalid);
        }

        Assert.Equal(SafeHandleIterations, releaseCount);
    }

    private sealed class TestSafeHandle : VNotchSafeHandle
    {
        private readonly Action _onRelease;

        public TestSafeHandle(nint handle, Action onRelease)
            : base(handle) => _onRelease = onRelease;

        protected override bool ReleaseHandle()
        {
            _onRelease();
            return true;
        }
    }
}
