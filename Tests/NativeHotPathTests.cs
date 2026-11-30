using System.IO;
using System.Net;
using System.Net.Http;
using System.Security;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using VNotch.Models;
using VNotch.Services;
using VNotch.Services.Clipboard;
using Xunit;
using Xunit.Abstractions;

namespace VNotch.Tests;

public sealed class NativeHotPathTests(ITestOutputHelper output)
{
    [Fact]
    public void NativeVaultImageAuthenticatesBeforeExportAndAllocatesOnlyOneManagedPayload()
    {
        string root = Path.Combine(Path.GetTempPath(), "VNotch-native-vault-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(root);
        try
        {
            using var vault = new ClipboardVault(root);
            using var pin = new SecureString();
            foreach (char digit in "123456") pin.AppendChar(digit);
            Assert.True(vault.Unlock(pin, true));
            string path = Path.Combine(root, "image.enc");
            byte[] expected = RandomNumberGenerator.GetBytes(1_000_000);
            byte[] envelope = vault.Seal(expected);
            File.WriteAllBytes(path, envelope);
            _ = vault.ReadImage(path, default); // Warm interop and FileStream paths.
            long before = GC.GetAllocatedBytesForCurrentThread();
            byte[] actual = vault.ReadImage(path, default);
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            output.WriteLine($"Vault image ({expected.Length:N0} bytes): {allocated:N0} managed bytes including the returned payload.");
            Assert.Equal(expected, actual);
            Assert.True(allocated < expected.Length + 64 * 1024, $"Allocated {allocated:N0} managed bytes.");
            using var exported = new MemoryStream();
            vault.CopyImage(path, exported);
            Assert.Equal(expected, exported.ToArray());
            envelope[12] ^= 1; File.WriteAllBytes(path, envelope);
            using var rejected = new MemoryStream();
            Assert.Throws<CryptographicException>(() => vault.ReadImage(path, default));
            Assert.Throws<CryptographicException>(() => vault.CopyImage(path, rejected));
            Assert.Equal(0, rejected.Length);
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    private sealed class ShortReads(byte[] bytes) : Stream
    {
        private int _offset;
        public override bool CanRead => true;
        public override bool CanSeek => false;
        public override bool CanWrite => false;
        public override long Length => throw new NotSupportedException();
        public override long Position { get => _offset; set => throw new NotSupportedException(); }
        public override int Read(byte[] buffer, int offset, int count)
        {
            int length = Math.Min(Math.Min(count, 3), bytes.Length - _offset);
            bytes.AsSpan(_offset, length).CopyTo(buffer.AsSpan(offset, length)); _offset += length;
            return length;
        }
        public override ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default)
        {
            cancellationToken.ThrowIfCancellationRequested();
            int length = Math.Min(Math.Min(buffer.Length, 3), bytes.Length - _offset);
            bytes.AsMemory(_offset, length).CopyTo(buffer); _offset += length;
            return ValueTask.FromResult(length);
        }
        public override void Flush() => throw new NotSupportedException();
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
    }
}
