using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Threading;
using VNotch.Controllers;
using VNotch.Controls;
using VNotch.Interop;
using VNotch.Models;
using VNotch.Modules;
using VNotch.Presenters;
using VNotch.Services;

namespace VNotch;

public partial class SettingsWindow
{
    #region Smooth Scroll

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSmoothScrollStepRequest
    {
        public double CurrentOffset;
        public double TargetOffset;
        public double Velocity;
        public double MaxScroll;
        public double Friction;
        public double MinVelocity;
        public double DtSeconds;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct VnSmoothScrollStepOut
    {
        public double NextOffset;
        public double NextVelocity;
        public byte Settled;
        private byte _pad0, _pad1, _pad2, _pad3, _pad4, _pad5, _pad6;
    }

    [LibraryImport(NativeAbi.RustLibraryName)]
    private static partial int vn_ui_smooth_scroll_step_v2(
        in VnSmoothScrollStepRequest req,
        out VnSmoothScrollStepOut outStep);

    private double _scrollVelocity;
    internal double ScrollTarget => _scrollTarget;
    private double _scrollTarget;
    internal bool IsScrollAnimating => _isScrollAnimating;
    private bool _isScrollAnimating;
    private double _lastSmoothScrollOffset = double.NaN;
    private long _lastScrollTickTimestamp;
    private const double ScrollFriction = 0.82;
    private const double ScrollSensitivity = 1.2;
    private const double ScrollMinVelocity = 0.3;

    private bool IsAnyComboBoxDropDownOpen()
    {
        if (WidgetCombo?.IsDropDownOpen == true ||
            IdleWidgetCombo?.IsDropDownOpen == true ||
            MonitorCombo?.IsDropDownOpen == true ||
            LanguageCombo?.IsDropDownOpen == true ||
            CameraCombo?.IsDropDownOpen == true ||
            VisualizerAudioCombo?.IsDropDownOpen == true ||
            SkinCombo?.IsDropDownOpen == true ||
            GlassPresetCombo?.IsDropDownOpen == true ||
            ProcessPriorityCombo?.IsDropDownOpen == true ||
            GpuPreferenceCombo?.IsDropDownOpen == true)
        {
            return true;
        }

        // An open WPF ComboBox captures the mouse. Walking the full settings
        // tree here used to run on every wheel notch while the page was moving.
        return FindVisualAncestor<ComboBox>(Mouse.Captured as DependencyObject) is { IsDropDownOpen: true };
    }

    private void SettingsScrollViewer_ScrollChanged(object sender, ScrollChangedEventArgs e)
    {
        if (e.OriginalSource == SettingsScrollViewer && _isScrollAnimating && Math.Abs(e.VerticalChange) > 0.01)
        {
            if (double.IsNaN(_lastSmoothScrollOffset) || Math.Abs(e.VerticalOffset - _lastSmoothScrollOffset) > 1.5)
            {
                StopSmoothScroll();
            }
        }
        UpdateViewportFadeBars();
        UpdateAiUsageStickyPreview();
        if (e.OriginalSource == SettingsScrollViewer &&
            (e.ViewportHeightChange != 0 || e.ViewportWidthChange != 0 || e.ExtentHeightChange != 0 ||
             e.VerticalOffset >= _nextRevealBelow || e.VerticalOffset <= _nextRevealAbove))
            RevealVisibleComponents();
    }

    internal void UpdateViewportFadeBars()
    {
        if (ViewportTopFade == null || ViewportBottomFade == null || SettingsScrollViewer == null)
            return;
        if (ChangelogPage?.Visibility == Visibility.Visible || SettingsScrollViewer.Visibility != Visibility.Visible)
        {
            ViewportTopFade.Opacity = 0;
            ViewportBottomFade.Opacity = 0;
            return;
        }

        double offset = SettingsScrollViewer.VerticalOffset;
        double scrollable = SettingsScrollViewer.ScrollableHeight;
        ViewportTopFade.Opacity = scrollable > 1 ? Math.Clamp(offset / 24.0, 0.0, 1.0) : 0.0;
        ViewportBottomFade.Opacity = scrollable > 1 ? Math.Clamp((scrollable - offset) / 24.0, 0.0, 1.0) : 0.0;
    }

    internal void SettingsScrollViewer_PreviewMouseWheel(object sender, MouseWheelEventArgs e)
    {
        if (IsAnyComboBoxDropDownOpen())
        {
            // A ComboBox popup is logically connected to this window, so this
            var dropdownScrollViewer = FindVisualAncestor<ScrollViewer>(e.OriginalSource as DependencyObject);
            if (dropdownScrollViewer != null && !ReferenceEquals(dropdownScrollViewer, SettingsScrollViewer))
            {
                double target = CalculateDropDownWheelTarget(
                    dropdownScrollViewer.VerticalOffset,
                    dropdownScrollViewer.ScrollableHeight,
                    e.Delta);
                dropdownScrollViewer.ScrollToVerticalOffset(target);
            }

            // Never scroll the settings page behind an open dropdown.
            e.Handled = true;
            return;
        }

        e.Handled = true;

        double delta = -e.Delta * ScrollSensitivity;
        double maxScroll = SettingsScrollViewer.ScrollableHeight;

        if (!_isScrollAnimating)
        {
            _scrollTarget = SettingsScrollViewer.VerticalOffset;
        }

        _scrollVelocity += delta * 0.3;
        _scrollTarget = Math.Clamp(_scrollTarget + delta, 0, maxScroll);

        if (!_isScrollAnimating)
        {
            _isScrollAnimating = true;
            _lastScrollTickTimestamp = Stopwatch.GetTimestamp();
            CompositionTarget.Rendering -= SmoothScroll_Tick;
            CompositionTarget.Rendering += SmoothScroll_Tick;
        }
    }

    internal void StopSmoothScroll()
    {
        _scrollVelocity = 0;
        _scrollTarget = 0;
        _lastSmoothScrollOffset = double.NaN;
        if (!_isScrollAnimating) return;
        _isScrollAnimating = false;
        CompositionTarget.Rendering -= SmoothScroll_Tick;
    }

    internal static double CalculateDropDownWheelTarget(double currentOffset, double scrollableHeight, int wheelDelta)
    {
        const double wheelScale = 0.35;
        return Math.Clamp(currentOffset - wheelDelta * wheelScale, 0, Math.Max(0, scrollableHeight));
    }

    private static T? FindVisualAncestor<T>(DependencyObject? source) where T : DependencyObject
    {
        var current = source;
        while (current != null)
        {
            if (current is T match)
                return match;

            current = current is Visual
                ? VisualTreeHelper.GetParent(current)
                : LogicalTreeHelper.GetParent(current);
        }

        return null;
    }

    private void SmoothScroll_Tick(object? sender, EventArgs e)
    {
        if (_isClosing || SettingsScrollViewer is not { IsVisible: true })
        {
            StopSmoothScroll();
            return;
        }

        long now = Stopwatch.GetTimestamp();
        double dtSeconds = _lastScrollTickTimestamp > 0
            ? (now - _lastScrollTickTimestamp) / (double)Stopwatch.Frequency
            : 1.0 / 60.0;
        _lastScrollTickTimestamp = now;

        double maxScroll = SettingsScrollViewer.ScrollableHeight;
        _scrollTarget = Math.Clamp(_scrollTarget, 0, maxScroll);
        double current = SettingsScrollViewer.VerticalOffset;

        var req = new VnSmoothScrollStepRequest
        {
            CurrentOffset = current,
            TargetOffset = _scrollTarget,
            Velocity = _scrollVelocity,
            MaxScroll = maxScroll,
            Friction = ScrollFriction,
            MinVelocity = ScrollMinVelocity,
            DtSeconds = dtSeconds
        };
        _ = vn_ui_smooth_scroll_step_v2(in req, out var step);

        _scrollVelocity = step.NextVelocity;
        _lastSmoothScrollOffset = step.NextOffset;
        SettingsScrollViewer.ScrollToVerticalOffset(step.NextOffset);

        if (step.Settled != 0)
        {
            _isScrollAnimating = false;
            CompositionTarget.Rendering -= SmoothScroll_Tick;
        }
    }

    #endregion
}
