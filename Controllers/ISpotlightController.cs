using System.Windows;
using VNotch.Models;

namespace VNotch.Controllers;

public interface ISpotlightController : IDisposable
{
    bool IsHotkeyRegistered { get; }
    void Initialize(Window host, NotchSettings settings);
    void ApplySettings(NotchSettings settings);
}
