using System.Windows.Controls;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    private async Task LoadCameraDevices()
    {
        try
        {
            var cameras = await Task.Run(() =>
            {
                var devices = M13Native.EnumerateColorDevices();
                var list = new List<CameraDeviceItem>(devices.Count);
                foreach (var device in devices)
                {
                    list.Add(new CameraDeviceItem { Id = device.Id, Name = device.Name });
                }

                if (list.Count == 0)
                {
                    list.Add(new CameraDeviceItem { Id = string.Empty, Name = Loc.Get("settings.camera.none") });
                }

                return list;
            }, CancellationToken.None);

            if (_isClosing || Dispatcher.HasShutdownStarted)
            {
                return;
            }

            bool wasLoading = _isLoadingSettings;
            _isLoadingSettings = true;
            try
            {
                CameraCombo.ItemsSource = cameras;
                CameraCombo.DisplayMemberPath = "Name";

                int selectedIdx = cameras.FindIndex(c => c.Id == _settings.CameraDeviceId);
                CameraCombo.SelectedIndex = selectedIdx >= 0 ? selectedIdx : 0;
            }
            finally { _isLoadingSettings = wasLoading; }
        }
        catch
        {
            if (_isClosing || Dispatcher.HasShutdownStarted)
            {
                return;
            }

            bool wasLoading = _isLoadingSettings;
            _isLoadingSettings = true;
            try
            {
                CameraCombo.ItemsSource = new[] { new CameraDeviceItem { Id = string.Empty, Name = Loc.Get("settings.camera.none") } };
                CameraCombo.DisplayMemberPath = "Name";
                CameraCombo.SelectedIndex = 0;
            }
            finally { _isLoadingSettings = wasLoading; }
        }
    }

    private void CameraCombo_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (CameraCombo.SelectedItem is CameraDeviceItem item)
        {
            _settings.CameraDeviceId = item.Id;
            if (!_isLoadingSettings)
            {
                PushLivePreview();
            }
        }
    }
}
