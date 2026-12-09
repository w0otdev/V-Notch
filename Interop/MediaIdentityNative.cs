using System.Runtime.InteropServices;
using VNotch.Models;
namespace VNotch.Interop;
internal static unsafe partial class MediaIdentityNative
{
    [StructLayout(LayoutKind.Sequential)]
    private struct Text { public char* Pointer; public uint Length; public uint Reserved; }
    [StructLayout(LayoutKind.Sequential)]
    private struct Identity { public Text Track, Artist, Source, Session; }
    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_media_same_track(in Identity left, in Identity right, out byte same);
    private static Text Slice(char* pointer, string? value) => new() { Pointer = pointer, Length = (uint)(value?.Length ?? 0) };
    internal static bool SameTrack(MediaInfo left, MediaInfo right)
    {
        var (leftTrack, leftArtist, leftSource, leftSession) = (left.CurrentTrack, left.CurrentArtist, left.MediaSource, left.SessionInstanceKey);
        var (rightTrack, rightArtist, rightSource, rightSession) = (right.CurrentTrack, right.CurrentArtist, right.MediaSource, right.SessionInstanceKey);
        fixed (char* lt = leftTrack, la = leftArtist, ls = leftSource, li = leftSession,
            rt = rightTrack, ra = rightArtist, rs = rightSource, ri = rightSession)
        {
            var a = new Identity { Track = Slice(lt, leftTrack), Artist = Slice(la, leftArtist), Source = Slice(ls, leftSource), Session = Slice(li, leftSession) };
            var b = new Identity { Track = Slice(rt, rightTrack), Artist = Slice(ra, rightArtist), Source = Slice(rs, rightSource), Session = Slice(ri, rightSession) };
            NativeResult.RequireSuccess(vn_media_same_track(in a, in b, out byte same), nameof(vn_media_same_track));
            return same != 0;
        }
    }
}
