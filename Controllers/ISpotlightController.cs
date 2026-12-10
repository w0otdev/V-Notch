using System.Windows;
using VNotch.Models;

namespace VNotch.Controllers;

public interface ISpotlightController : IDisposable
{
    Task ShutdownAsync();
    bool IsHotkeyRegistered { get; }
    void Initialize(Window host, NotchSettings settings);
    void ApplySettings(NotchSettings settings);
}
