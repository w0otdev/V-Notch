using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;

internal static class StartupHook
{
    private static readonly List<RegistryKey> Handles = new();
    public static void Initialize()
    {
        string? requested = Environment.GetEnvironmentVariable("VNOTCH_PERF_SANDBOX");
        if (requested is null) return;
        string root = Path.GetFullPath(requested);
        string? artifacts = Environment.GetEnvironmentVariable("VNOTCH_QA_ARTIFACT_DIR");
        if (artifacts is null || !root.StartsWith(Path.GetFullPath(artifacts) + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("Private hive must remain inside the explicit test artifact directory.");
        string processRoot = Path.Combine(root, "registry-" + Environment.ProcessId);
        Directory.CreateDirectory(processRoot);
        string file = Path.Combine(processRoot, "registry.hiv");
        Check(ORCreateHive(out var offline));
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            string sid = identity.User?.Value
                ?? throw new InvalidOperationException("Current user SID is unavailable.");
            string sddl = $"D:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;KA;;;{sid})";
            if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, out var descriptor, IntPtr.Zero)) throw new Win32Exception();
            try { Check(ORSetKeySecurity(offline, 4, descriptor)); }
            finally { LocalFree(descriptor); }
            Check(ORSaveHive(offline, file, 6, 1));
        }
        finally { Check(ORCloseHive(offline)); }
        Check(RegLoadAppKeyW(file, out var hive, 0xF003F, 1, 0));
        var registry = RegistryKey.FromHandle(new SafeRegistryHandle(hive, ownsHandle: true));
        Handles.Add(registry);
        var currentUser = registry.CreateSubKey("HKCU", writable: true);
        Handles.Add(currentUser);
        Check(RegOverridePredefKey(new IntPtr(unchecked((int)0x80000001)), currentUser.Handle.DangerousGetHandle()));
        using (var environment = currentUser.CreateSubKey("Environment")) { environment.SetValue("VNotchTestHive", "1"); }
        string probeName = @"Software\VNotchPerfIsolation\Probe";
        using (var probe = Registry.CurrentUser.CreateSubKey(probeName)) probe.SetValue("Proof", file);
        using (var proof = registry.OpenSubKey(@"HKCU\" + probeName))
        {
            if (!string.Equals(proof?.GetValue("Proof") as string, file, StringComparison.Ordinal)) throw new InvalidOperationException("Registry override did not reach private hive");
        }
        Console.Error.WriteLine("PERF_PRIVATE_HKCU_READY " + file);
    }
    private static void Check(uint result) { if (result != 0) throw new Win32Exception((int)result); }
    [DllImport("offreg.dll")] private static extern uint ORSetKeySecurity(IntPtr hive, uint info, IntPtr descriptor);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode)][return: MarshalAs(UnmanagedType.Bool)] private static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string sddl, uint revision, out IntPtr descriptor, IntPtr length);
    [DllImport("kernel32.dll")] private static extern IntPtr LocalFree(IntPtr memory);
    [DllImport("offreg.dll")] private static extern uint ORCreateHive(out IntPtr hive);
    [DllImport("offreg.dll", CharSet = CharSet.Unicode)] private static extern uint ORSaveHive(IntPtr hive, string file, uint major, uint minor);
    [DllImport("offreg.dll")] private static extern uint ORCloseHive(IntPtr hive);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode)] private static extern uint RegLoadAppKeyW(string file, out IntPtr hive, uint access, uint options, uint reserved);
    [DllImport("advapi32.dll")] private static extern uint RegOverridePredefKey(IntPtr key, IntPtr replacement);
}
