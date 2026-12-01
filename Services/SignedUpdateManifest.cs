using System.IO;
using VNotch.Interop;

namespace VNotch.Services;

internal sealed record SignedUpdateManifest(int SchemaVersion, string Version, string InstallerName, long Size, string Sha256)
{
    internal const int MaximumManifestBytes = 16 * 1024;
    internal const string ManifestSuffix = ".manifest.json";
    internal const string SignatureSuffix = ".manifest.sig";

    internal static string ReadPinnedPublicKey()
    {
        using Stream stream = typeof(SignedUpdateManifest).Assembly
            .GetManifestResourceStream("VNotch.UpdatePublicKey.pem")
            ?? throw new InvalidOperationException("Update verification key is missing.");
        using var reader = new StreamReader(stream);
        return reader.ReadToEnd();
    }

    internal static SignedUpdateManifest Verify(
        byte[] payload,
        byte[] signature,
        string publicKey,
        string expectedVersion,
        string expectedInstaller,
        string currentVersion) =>
        UpdaterSafeHandle.VerifyManifest(
            payload,
            signature,
            publicKey,
            expectedVersion,
            expectedInstaller,
            currentVersion);
}
