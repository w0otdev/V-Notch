using System.IO;

namespace VNotch.Services;

// BitmapImage retains StreamSource even with OnLoad. Release the encoded
// array on disposal so a decoded bitmap only keeps its pixel data alive.
internal sealed class ReleasingImageStream(byte[] bytes, int length) : Stream
{
    private MemoryStream? _stream = new(bytes, 0, length, writable: false);
    private MemoryStream Inner => _stream ?? throw new ObjectDisposedException(nameof(ReleasingImageStream));
    public override bool CanRead => _stream?.CanRead == true;
    public override bool CanSeek => _stream?.CanSeek == true;
    public override bool CanWrite => false;
    public override long Length => Inner.Length;
    public override long Position { get => Inner.Position; set => Inner.Position = value; }
    public override int Read(byte[] buffer, int offset, int count) => Inner.Read(buffer, offset, count);
    public override long Seek(long offset, SeekOrigin origin) => Inner.Seek(offset, origin);
    public override void Flush() { }
    public override void SetLength(long value) => throw new NotSupportedException();
    public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();
    protected override void Dispose(bool disposing) { _stream?.Dispose(); _stream = null; base.Dispose(disposing); }
}
