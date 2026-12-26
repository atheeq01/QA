using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.IO.Pipes;
using System.Linq;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Automation;

namespace QaForge.WindowsMcp;

internal sealed class WindowsUiDriver : IDisposable
{
    private const int MaxElements = 128;
    private const int MaxInputChars = 512;
    private static readonly string[] SensitiveKeywords =
    {
        "password", "passwd", "secret", "token", "api-key", "apikey", "credential", "ssn", "pin"
    };

    private readonly string _repoRoot;
    private readonly BlockingCollection<Action> _staQueue = new BlockingCollection<Action>();
    private readonly Thread _staThread;
    private readonly Dictionary<string, string> _secrets = new Dictionary<string, string>(StringComparer.Ordinal);
    private readonly Dictionary<string, AttachedSession> _sessions = new Dictionary<string, AttachedSession>(StringComparer.Ordinal);
    private string? _activeInputLeaseSessionId;
    private int _sessionSeq;

    private sealed class AttachedSession
    {
        public string SessionId { get; init; } = string.Empty;
        public string TargetKind { get; init; } = string.Empty;
        public uint Pid { get; init; }
        public ulong ProcessStartTime100ns { get; init; }
        public IntPtr Hwnd { get; init; }
        public string? StylePipe { get; init; }
        public string? StyleToken { get; init; }
        public ulong ObservationRevision { get; set; } = 1;
        public Dictionary<ulong, List<WinObservedElement>> Snapshots { get; } = new Dictionary<ulong, List<WinObservedElement>>();
    }

    public WindowsUiDriver(string repoRoot)
    {
        _repoRoot = NormalizeWindowsPath(repoRoot);
        _secrets["fixture.password"] = "SYNTHETIC_VALID_PASS_2026";
        _secrets["fixture.wrong_password"] = "SYNTHETIC_WRONG_PASS_0000";

        _staThread = new Thread(StaLoop)
        {
            IsBackground = true,
            Name = "QaForge-UIA-STA"
        };
        _staThread.SetApartmentState(ApartmentState.STA);
        _staThread.Start();
    }

    private void StaLoop()
    {
        foreach (var work in _staQueue.GetConsumingEnumerable())
        {
            work();
        }
    }

    public T RunWithWatchdog<T>(Func<T> func, uint timeoutMs)
    {
        var boundedMs = (int)Math.Clamp(timeoutMs, 200u, 30000u);
        var tcs = new TaskCompletionSource<T>(TaskCreationOptions.RunContinuationsAsynchronously);
        _staQueue.Add(() =>
        {
            try
            {
                tcs.TrySetResult(func());
            }
            catch (Exception ex)
            {
                tcs.TrySetException(ex);
            }
        });

        if (!tcs.Task.Wait(boundedMs))
        {
            // A timed-out STA call can still mutate the desktop. End this worker so
            // no queued or late action runs after the caller observes a failure.
            Console.Error.WriteLine($"UIA worker watchdog deadline ({boundedMs}ms) exceeded");
            Environment.Exit(124);
            throw new TimeoutException("UIA worker stopped after watchdog deadline");
        }
        return tcs.Task.GetAwaiter().GetResult();
    }

    private string? ClassifyApprovedProcess(Process proc)
    {
        try
        {
            var exePath = proc.MainModule?.FileName;
            if (string.IsNullOrWhiteSpace(exePath))
            {
                return null;
            }
            var fullExe = NormalizeWindowsPath(exePath);
            foreach (var configuration in new[] { "Debug", "Release" })
            {
                var winformsExe = Path.Combine(_repoRoot, "fixtures", "winforms", "QaForge.WinFormsFixture", "bin", configuration, "net9.0-windows", "QaForge.WinFormsFixture.exe");
                if (string.Equals(fullExe, winformsExe, StringComparison.OrdinalIgnoreCase))
                {
                    return "winforms";
                }
                var wpfExe = Path.Combine(_repoRoot, "fixtures", "wpf", "QaForge.WpfFixture", "bin", configuration, "net9.0-windows", "QaForge.WpfFixture.exe");
                if (string.Equals(fullExe, wpfExe, StringComparison.OrdinalIgnoreCase))
                {
                    return "wpf";
                }
                var tauriExe = Path.Combine(_repoRoot, "fixtures", "tauri", "src-tauri", "target", configuration.ToLowerInvariant(), "qa-forge-tauri-fixture.exe");
                if (string.Equals(fullExe, tauriExe, StringComparison.OrdinalIgnoreCase))
                {
                    return "tauri";
                }
            }
            return null;
        }
        catch
        {
            return null;
        }
    }

    private static string NormalizeWindowsPath(string path)
    {
        var full = Path.GetFullPath(path);
        return full.StartsWith(@"\\?\", StringComparison.Ordinal) ? full[4..] : full;
    }

    public SessionListReport SessionList()
    {
        var targets = new List<WinCandidateTarget>();
        foreach (var proc in Process.GetProcesses())
        {
            using (proc)
            {
                var kind = ClassifyApprovedProcess(proc);
                if (kind is null)
                {
                    continue;
                }
                var pid = (uint)proc.Id;
                var start100 = Win32Native.QueryProcessStartTime100ns(pid);
                var hwnd = Win32Native.FindMainVisibleWindow(pid);
                if (start100 is null || hwnd == IntPtr.Zero)
                {
                    continue;
                }
                var dpi = Win32Native.GetDpiForWindow(hwnd);
                if (dpi == 0)
                {
                    dpi = 96;
                }
                targets.Add(new WinCandidateTarget
                {
                    TargetKind = kind,
                    Pid = pid,
                    ProcessStartTime100ns = start100.Value,
                    Hwnd = hwnd.ToInt64(),
                    WindowTitle = Win32Native.ReadWindowTitle(hwnd),
                    Dpi = dpi
                });
            }
        }
        return new SessionListReport { SchemaVersion = 1, Targets = targets };
    }

    public SessionAttachReport SessionAttach(SessionAttachArgs args)
    {
        using var proc = Process.GetProcessById((int)args.Pid);
        var kind = ClassifyApprovedProcess(proc)
            ?? throw new InvalidOperationException($"process {args.Pid} is not an approved synthetic Windows fixture");

        var actualStart = Win32Native.QueryProcessStartTime100ns(args.Pid)
            ?? throw new InvalidOperationException("failed querying process creation time");
        if (!args.ExpectedStartTime100ns.HasValue || args.ExpectedStartTime100ns.Value != actualStart)
        {
            throw new InvalidOperationException("process creation-time identity is required and must match");
        }

        var waitMs = (int)(args.TimeoutMs ?? 5000);
        var sw = Stopwatch.StartNew();
        var hwnd = IntPtr.Zero;
        while (sw.ElapsedMilliseconds < waitMs)
        {
            hwnd = Win32Native.FindMainVisibleWindow(args.Pid);
            if (hwnd != IntPtr.Zero)
            {
                break;
            }
            Thread.Sleep(40);
        }
        if (hwnd == IntPtr.Zero)
        {
            throw new InvalidOperationException($"no visible main window found for approved PID {args.Pid}");
        }

        if (_activeInputLeaseSessionId is not null)
        {
            throw new InvalidOperationException("desktop physical input lease is already held by another active session");
        }

        var sessionId = $"win-{Interlocked.Increment(ref _sessionSeq):D3}-{args.Pid}";
        var helperSnapshot = TryQueryStyleHelper(args.StylePipe, args.StyleToken);
        var helperConnected = helperSnapshot is not null;

        var session = new AttachedSession
        {
            SessionId = sessionId,
            TargetKind = kind,
            Pid = args.Pid,
            ProcessStartTime100ns = actualStart,
            Hwnd = hwnd,
            StylePipe = helperConnected ? args.StylePipe : null,
            StyleToken = helperConnected ? args.StyleToken : null,
            ObservationRevision = 1
        };
        _sessions[sessionId] = session;
        _activeInputLeaseSessionId = sessionId;

        var dpi = Win32Native.GetDpiForWindow(hwnd);
        if (dpi == 0)
        {
            dpi = 96;
        }

        return new SessionAttachReport
        {
            SchemaVersion = 1,
            SessionId = sessionId,
            TargetKind = kind,
            Pid = args.Pid,
            ProcessStartTime100ns = actualStart,
            Hwnd = hwnd.ToInt64(),
            Dpi = dpi,
            ScaleFactor = Math.Round(dpi / 96.0, 4),
            ObservationRevision = 1,
            InputLeaseAcquired = true,
            StyleHelperConnected = helperConnected,
            Capabilities = new List<string>
            {
                "uia_observe",
                "uia_find",
                "window_capture_masked",
                "uia_semantic_act",
                "win32_physical_act",
                helperConnected ? "debug_style_helper" : "external_uia_only"
            }
        };
    }

    public Dictionary<string, object?> SessionClose(string sessionId)
    {
        var removed = _sessions.Remove(sessionId);
        if (_activeInputLeaseSessionId == sessionId)
        {
            _activeInputLeaseSessionId = null;
        }
        return new Dictionary<string, object?>
        {
            ["schema_version"] = 1,
            ["session_id"] = sessionId,
            ["closed"] = removed,
            ["input_lease_released"] = _activeInputLeaseSessionId is null
        };
    }

    private AttachedSession VerifyLiveSession(string sessionId)
    {
        if (!_sessions.TryGetValue(sessionId, out var s))
        {
            throw new InvalidOperationException($"unknown session_id '{sessionId}'");
        }
        var liveStart = Win32Native.QueryProcessStartTime100ns(s.Pid);
        if (liveStart != s.ProcessStartTime100ns || !Win32Native.IsWindow(s.Hwnd))
        {
            throw new InvalidOperationException("target window or process exited or changed identity");
        }
        return s;
    }

    public UiObserveReport UiObserve(string sessionId)
    {
        var s = VerifyLiveSession(sessionId);
        var (elements, _, truncated, styleMode, dpi, winRect) = ObserveSessionInternal(s);
        s.Snapshots[s.ObservationRevision] = elements;

        return new UiObserveReport
        {
            SchemaVersion = 1,
            SessionId = s.SessionId,
            TargetKind = s.TargetKind,
            Pid = s.Pid,
            ProcessStartTime100ns = s.ProcessStartTime100ns,
            Hwnd = s.Hwnd.ToInt64(),
            ObservationRevision = s.ObservationRevision,
            WindowTitle = Win32Native.ReadWindowTitle(s.Hwnd),
            Dpi = dpi,
            ScaleFactor = Math.Round(dpi / 96.0, 4),
            StyleMode = styleMode,
            Truncated = truncated,
            Elements = elements
        };
    }

    private (
        List<WinObservedElement> Elements,
        List<(WinObservedElement Summary, AutomationElement Raw, string? AncestorId)> RawPairs,
        bool Truncated,
        string StyleMode,
        uint Dpi,
        Win32Native.Rect WinRect
    ) ObserveSessionInternal(AttachedSession s)
    {
        if (!Win32Native.GetWindowRect(s.Hwnd, out var winRect))
        {
            throw new InvalidOperationException("failed reading window bounds");
        }
        var dpi = Win32Native.GetDpiForWindow(s.Hwnd);
        if (dpi == 0)
        {
            dpi = 96;
        }
        var scale = dpi / 96.0;

        var helperMap = new Dictionary<string, StyleHelperControlEntry>(StringComparer.Ordinal);
        var styleMode = "external_uia_only";
        var helperSnap = TryQueryStyleHelper(s.StylePipe, s.StyleToken);
        if (helperSnap is not null)
        {
            styleMode = "debug_helper";
            foreach (var c in helperSnap.Controls)
            {
                if (!string.IsNullOrWhiteSpace(c.AutomationId))
                {
                    helperMap[c.AutomationId] = c;
                }
            }
        }

        var rootEl = AutomationElement.FromHandle(s.Hwnd);
        var elements = new List<WinObservedElement>();
        var rawPairs = new List<(WinObservedElement, AutomationElement, string?)>();
        var truncated = false;

        var walker = TreeWalker.ControlViewWalker;
        var stack = new Stack<(AutomationElement El, string? ViewAncestor, int Depth)>();
        var firstChild = walker.GetFirstChild(rootEl);
        var rootChildren = new List<AutomationElement>();
        while (firstChild is not null)
        {
            rootChildren.Add(firstChild);
            firstChild = walker.GetNextSibling(firstChild);
        }
        for (var i = rootChildren.Count - 1; i >= 0; i--)
        {
            stack.Push((rootChildren[i], null, 1));
        }

        while (stack.Count > 0)
        {
            if (elements.Count >= MaxElements)
            {
                truncated = true;
                break;
            }

            var (cur, ancestorView, depth) = stack.Pop();
            AutomationElement.AutomationElementInformation info;
            try
            {
                info = cur.Current;
            }
            catch (ElementNotAvailableException)
            {
                continue;
            }

            var autoId = string.IsNullOrWhiteSpace(info.AutomationId) ? null : info.AutomationId;
            var role = MapControlType(info.ControlType);
            var rawName = string.IsNullOrWhiteSpace(info.Name) ? null : info.Name;
            var sensitive = info.IsPassword || IsSensitiveText(autoId) || IsSensitiveText(rawName);
            var offscreen = info.IsOffscreen;
            var rect = info.BoundingRectangle;
            var hasValidBounds = !rect.IsEmpty && !double.IsInfinity(rect.Left) && rect.Width > 0 && rect.Height > 0;
            var visible = !offscreen && hasValidBounds;

            var patterns = DetectPatterns(cur);
            var physX = hasValidBounds ? Math.Round(rect.Left, 2) : 0.0;
            var physY = hasValidBounds ? Math.Round(rect.Top, 2) : 0.0;
            var physW = hasValidBounds ? Math.Round(rect.Width, 2) : 0.0;
            var physH = hasValidBounds ? Math.Round(rect.Height, 2) : 0.0;

            var relX = hasValidBounds ? Math.Round(rect.Left - winRect.Left, 2) : 0.0;
            var relY = hasValidBounds ? Math.Round(rect.Top - winRect.Top, 2) : 0.0;

            WinElementStyle? style = null;
            if (!sensitive)
            {
                if (autoId is not null && helperMap.TryGetValue(autoId, out var hc))
                {
                    style = new WinElementStyle
                    {
                        Foreground = hc.Foreground,
                        Background = hc.Background,
                        FontFamily = hc.FontFamily,
                        FontSize = hc.FontSize,
                        FontWeight = hc.FontWeight,
                        Padding = hc.Padding
                    };
                }
                else
                {
                    style = UnknownExternalStyle();
                }
            }

            var summary = new WinObservedElement
            {
                AutomationId = autoId,
                Role = role,
                Name = sensitive ? "[REDACTED]" : rawName,
                ClassName = info.ClassName ?? string.Empty,
                Enabled = info.IsEnabled,
                Visible = visible,
                Offscreen = offscreen,
                Redacted = sensitive,
                Patterns = patterns,
                BoundsPhysicalPx = new WinRectBounds { Unit = "physical_px", X = physX, Y = physY, Width = physW, Height = physH },
                BoundsWindowPx = new WinRectBounds { Unit = "physical_px", X = relX, Y = relY, Width = physW, Height = physH },
                BoundsDip = new WinRectBounds
                {
                    Unit = "dip",
                    X = Math.Round(relX / scale, 2),
                    Y = Math.Round(relY / scale, 2),
                    Width = Math.Round(physW / scale, 2),
                    Height = Math.Round(physH / scale, 2)
                },
                Style = style
            };

            if (visible || autoId is not null)
            {
                elements.Add(summary);
                rawPairs.Add((summary, cur, ancestorView));
            }

            var nextAncestor = autoId is "LoginView" or "DashboardView" ? autoId : ancestorView;
            if (depth < 24)
            {
                var children = new List<AutomationElement>();
                var c = walker.GetFirstChild(cur);
                while (c is not null)
                {
                    children.Add(c);
                    c = walker.GetNextSibling(c);
                }
                for (var i = children.Count - 1; i >= 0; i--)
                {
                    stack.Push((children[i], nextAncestor, depth + 1));
                }
            }
        }

        return (elements, rawPairs, truncated, styleMode, dpi, winRect);
    }

    public UiFindReport UiFind(UiFindArgs args)
    {
        var s = VerifyLiveSession(args.SessionId);
        if (args.ExpectedRevision.HasValue && args.ExpectedRevision.Value != s.ObservationRevision)
        {
            return new UiFindReport
            {
                SchemaVersion = 1,
                Status = "stale_revision",
                MatchCount = 0,
                ObservationRevision = s.ObservationRevision,
                Element = null
            };
        }

        var (_, rawPairs, truncated, _, _, _) = ObserveSessionInternal(s);
        if (truncated)
        {
            return new UiFindReport
            {
                SchemaVersion = 1,
                Status = "unsupported",
                MatchCount = 0,
                ObservationRevision = s.ObservationRevision,
                Element = null
            };
        }

        var matches = FilterMatches(rawPairs, args.Locator);
        return matches.Count switch
        {
            0 => new UiFindReport
            {
                SchemaVersion = 1,
                Status = "zero",
                MatchCount = 0,
                ObservationRevision = s.ObservationRevision,
                Element = null
            },
            1 => new UiFindReport
            {
                SchemaVersion = 1,
                Status = "found",
                MatchCount = 1,
                ObservationRevision = s.ObservationRevision,
                Element = matches[0].Summary
            },
            var n => new UiFindReport
            {
                SchemaVersion = 1,
                Status = "ambiguous",
                MatchCount = n,
                ObservationRevision = s.ObservationRevision,
                Element = null
            }
        };
    }

    private static List<(WinObservedElement Summary, AutomationElement Raw, string? AncestorId)> FilterMatches(
        List<(WinObservedElement Summary, AutomationElement Raw, string? AncestorId)> pairs,
        WinLocator locator)
    {
        return pairs.Where(p =>
        {
            if (!p.Summary.Visible)
            {
                return false;
            }
            if (!string.IsNullOrWhiteSpace(locator.AncestorAutomationId)
                && !string.Equals(p.AncestorId, locator.AncestorAutomationId, StringComparison.Ordinal))
            {
                return false;
            }

            if (string.Equals(locator.Kind, "automation_id", StringComparison.Ordinal))
            {
                return !string.IsNullOrWhiteSpace(locator.AutomationId)
                    && string.Equals(p.Summary.AutomationId, locator.AutomationId, StringComparison.Ordinal);
            }
            if (string.Equals(locator.Kind, "role_and_name", StringComparison.Ordinal))
            {
                return !p.Summary.Redacted
                    && !string.IsNullOrWhiteSpace(locator.Role)
                    && !string.IsNullOrWhiteSpace(locator.Name)
                    && string.Equals(p.Summary.Role, locator.Role, StringComparison.Ordinal)
                    && string.Equals(p.Summary.Name, locator.Name, StringComparison.Ordinal);
            }
            return false;
        }).ToList();
    }

    public UiCaptureReport UiCapture(UiCaptureArgs args)
    {
        ValidateCaptureId(args.CaptureId);
        for (var attempt = 0; attempt < 3; attempt++)
        {
            var report = TryCaptureStable(args);
            if (report is not null)
            {
                return report;
            }
            if (attempt < 2)
            {
                Thread.Sleep(50);
            }
        }
        throw new InvalidOperationException("refusing screenshot capture: window or sensitive control geometry did not stabilize");
    }

    private UiCaptureReport? TryCaptureStable(UiCaptureArgs args)
    {
        var s = VerifyLiveSession(args.SessionId);
        if (Win32Native.IsIconic(s.Hwnd))
        {
            throw new InvalidOperationException("cannot capture minimized window safely");
        }

        if (!Win32Native.EnsureForeground(s.Hwnd, 800))
        {
            throw new InvalidOperationException("capture target did not become the foreground window");
        }
        var (elements, _, truncated, _, dpi, initialRect) = ObserveSessionInternal(s);
        if (truncated)
        {
            throw new InvalidOperationException("refusing screenshot capture: UIA observation truncated so complete masking cannot be proven");
        }

        var visualDir = Path.Combine(_repoRoot, ".qa-data", "visual");
        Directory.CreateDirectory(visualDir);
        var shotPath = Path.Combine(visualDir, $"{args.CaptureId}.png");
        var overlayPath = Path.Combine(visualDir, $"{args.CaptureId}.overlay.png");

        using var bmp = Win32Native.CaptureWindowBitmap(s.Hwnd, out var winRect);
        var (afterElements, _, afterTruncated, _, afterDpi, afterRect) = ObserveSessionInternal(s);
        var beforeSensitive = elements.Where(e => e.Redacted && e.Visible)
            .Select(e => (e.AutomationId, e.BoundsWindowPx.X, e.BoundsWindowPx.Y,
                e.BoundsWindowPx.Width, e.BoundsWindowPx.Height)).ToArray();
        var afterSensitive = afterElements.Where(e => e.Redacted && e.Visible)
            .Select(e => (e.AutomationId, e.BoundsWindowPx.X, e.BoundsWindowPx.Y,
                e.BoundsWindowPx.Width, e.BoundsWindowPx.Height)).ToArray();
        Array.Sort(beforeSensitive);
        Array.Sort(afterSensitive);
        if (afterTruncated || dpi != afterDpi || !initialRect.Equals(winRect)
            || !winRect.Equals(afterRect) || !beforeSensitive.SequenceEqual(afterSensitive)
            || Win32Native.GetForegroundWindow() != s.Hwnd)
        {
            return null;
        }
        var redactedCount = 0;

        using (var gMask = Graphics.FromImage(bmp))
        using (var maskBrush = new SolidBrush(Color.FromArgb(255, 24, 24, 28)))
        {
            foreach (var el in elements.Where(e => e.Redacted && e.Visible))
            {
                var rx = Math.Max(0, (int)Math.Floor(el.BoundsWindowPx.X) - 2);
                var ry = Math.Max(0, (int)Math.Floor(el.BoundsWindowPx.Y) - 2);
                var rw = Math.Min(bmp.Width - rx, (int)Math.Ceiling(el.BoundsWindowPx.Width) + 4);
                var rh = Math.Min(bmp.Height - ry, (int)Math.Ceiling(el.BoundsWindowPx.Height) + 4);
                if (rw <= 0 || rh <= 0)
                {
                    throw new InvalidOperationException("failed computing valid mask bounds for sensitive control");
                }
                gMask.FillRectangle(maskBrush, rx, ry, rw, rh);
                redactedCount++;
            }
        }

        SaveBitmapAtomic(bmp, shotPath);

        using (var overlayBmp = (Bitmap)bmp.Clone())
        using (var gOv = Graphics.FromImage(overlayBmp))
        using (var pen = new Pen(Color.FromArgb(255, 22, 163, 74), 2f))
        using (var redactedPen = new Pen(Color.FromArgb(255, 220, 38, 38), 2f))
        using (var tagBrush = new SolidBrush(Color.FromArgb(230, 15, 23, 42)))
        using (var font = new Font("Segoe UI", 8f, FontStyle.Bold))
        {
            var idx = 1;
            foreach (var el in elements.Where(e => e.Visible && e.BoundsWindowPx.Width > 2 && e.BoundsWindowPx.Height > 2))
            {
                var r = new Rectangle(
                    Math.Max(0, (int)Math.Round(el.BoundsWindowPx.X)),
                    Math.Max(0, (int)Math.Round(el.BoundsWindowPx.Y)),
                    Math.Max(1, (int)Math.Round(el.BoundsWindowPx.Width)),
                    Math.Max(1, (int)Math.Round(el.BoundsWindowPx.Height)));
                gOv.DrawRectangle(el.Redacted ? redactedPen : pen, r);
                gOv.FillRectangle(tagBrush, r.X, Math.Max(0, r.Y - 14), 24, 14);
                gOv.DrawString(idx.ToString(), font, Brushes.White, r.X + 2, Math.Max(0, r.Y - 14));
                idx++;
            }
            SaveBitmapAtomic(overlayBmp, overlayPath);
        }

        return new UiCaptureReport
        {
            SchemaVersion = 1,
            SessionId = s.SessionId,
            CaptureId = args.CaptureId,
            ObservationRevision = s.ObservationRevision,
            Dpi = dpi,
            ScaleFactor = Math.Round(dpi / 96.0, 4),
            WindowWidthPx = winRect.Width,
            WindowHeightPx = winRect.Height,
            RedactedControlCount = redactedCount,
            ScreenshotPath = shotPath,
            OverlayPath = overlayPath
        };
    }

    public UiActOutcome UiAct(UiActArgs args)
    {
        var sw = Stopwatch.StartNew();
        var s = VerifyLiveSession(args.SessionId);

        if (args.ExpectedRevision.HasValue && args.ExpectedRevision.Value != s.ObservationRevision)
        {
            return Outcome("stale_revision", "revision_guard", s.ObservationRevision, sw, "expected_revision does not match current observation_revision");
        }

        if (string.Equals(args.Action.Kind, "scroll", StringComparison.Ordinal))
        {
            if (_activeInputLeaseSessionId != s.SessionId || !Win32Native.EnsureForeground(s.Hwnd))
            {
                return Outcome("blocked", "win32_wheel", s.ObservationRevision, sw, "window foreground or input lease unavailable");
            }
            if (!Win32Native.ScrollWheel(args.Action.DeltaY ?? 120))
            {
                return Outcome("error", "win32_wheel", s.ObservationRevision, sw, "SendInput scroll wheel failed");
            }
            s.ObservationRevision++;
            return Outcome("performed", "win32_wheel", s.ObservationRevision, sw, null);
        }

        if (args.Locator is null)
        {
            return Outcome("unsupported", "locator_guard", s.ObservationRevision, sw, "action requires a scoped locator");
        }

        var (allElements, rawPairs, truncated, _, _, _) = ObserveSessionInternal(s);
        if (truncated)
        {
            return Outcome("unsupported", "locator_guard", s.ObservationRevision, sw, "UIA tree truncated");
        }
        s.Snapshots[s.ObservationRevision] = allElements;

        var matches = FilterMatches(rawPairs, args.Locator);
        if (matches.Count == 0)
        {
            return Outcome("not_found", "uia_find", s.ObservationRevision, sw, "zero matching visible controls");
        }
        if (matches.Count > 1)
        {
            return Outcome("ambiguous", "uia_find", s.ObservationRevision, sw, $"locator matched {matches.Count} controls");
        }

        var (summary, uiaEl, _) = matches[0];
        if (!summary.Enabled)
        {
            return Outcome("disabled", "state_guard", s.ObservationRevision, sw, "refusing action on disabled control");
        }

        return args.Action.Kind switch
        {
            "click" => ExecClick(s, summary, uiaEl, args.Mode, sw),
            "fill" => ExecFill(s, summary, uiaEl, args.Action.Input, args.Mode, sw),
            "type_text" => ExecTypeText(s, summary, uiaEl, args.Action.Input, sw),
            "press_key" => ExecPressKey(s, uiaEl, args.Action.Key, sw),
            "select" => ExecSelect(s, uiaEl, args.Action.OptionValue, sw),
            "set_checked" => ExecSetChecked(s, uiaEl, args.Action.Checked ?? true, sw),
            "focus" => ExecFocus(s, uiaEl, sw),
            var other => Outcome("unsupported", "dispatch", s.ObservationRevision, sw, $"unsupported action kind '{other}'")
        };
    }

    private UiActOutcome ExecFocus(AttachedSession s, AutomationElement uiaEl, Stopwatch sw)
    {
        uiaEl.SetFocus();
        s.ObservationRevision++;
        return Outcome("performed", "uia_focus", s.ObservationRevision, sw, null);
    }

    private UiActOutcome ExecClick(
        AttachedSession s,
        WinObservedElement summary,
        AutomationElement uiaEl,
        string mode,
        Stopwatch sw)
    {
        if (string.Equals(mode, "pointer", StringComparison.Ordinal))
        {
            if (_activeInputLeaseSessionId != s.SessionId || !Win32Native.EnsureForeground(s.Hwnd))
            {
                return Outcome("blocked", "win32_pointer_click", s.ObservationRevision, sw, "foreground window or input lease check failed");
            }
            var cx = (int)Math.Round(summary.BoundsPhysicalPx.X + summary.BoundsPhysicalPx.Width / 2.0);
            var cy = (int)Math.Round(summary.BoundsPhysicalPx.Y + summary.BoundsPhysicalPx.Height / 2.0);

            // Hit-test via UIA ElementFromPoint before sending physical pointer click.
            var hitEl = AutomationElement.FromPoint(new System.Windows.Point(cx, cy));
            if (!IsSameOrDescendant(uiaEl, hitEl))
            {
                var hitId = hitEl?.Current.AutomationId;
                return Outcome(
                    "obscured",
                    "win32_pointer_click",
                    s.ObservationRevision,
                    sw,
                    $"target center ({cx},{cy}) is obscured by '{hitId ?? "another element"}'");
            }

            if (!Win32Native.ClickScreenPoint(cx, cy))
            {
                return Outcome("error", "win32_pointer_click", s.ObservationRevision, sw, "SendInput mouse click failed");
            }
            Thread.Sleep(30);
            s.ObservationRevision++;
            return Outcome("performed", "win32_pointer_click", s.ObservationRevision, sw, null);
        }

        if (uiaEl.TryGetCurrentPattern(InvokePattern.Pattern, out var patObj) && patObj is InvokePattern inv)
        {
            try
            {
                inv.Invoke();
                Thread.Sleep(25);
                s.ObservationRevision++;
                return Outcome("performed", "uia_invoke", s.ObservationRevision, sw, null);
            }
            catch (InvalidOperationException ex)
            {
                if (!uiaEl.Current.IsEnabled)
                {
                    return Outcome("disabled", "uia_invoke", s.ObservationRevision, sw, "target control is disabled");
                }
                var nativeHwnd = uiaEl.Current.NativeWindowHandle;
                if (nativeHwnd != 0 && Win32Native.PostMessage((IntPtr)nativeHwnd, Win32Native.BmClick, IntPtr.Zero, IntPtr.Zero))
                {
                    Thread.Sleep(25);
                    s.ObservationRevision++;
                    return Outcome("performed", "win32_bm_click", s.ObservationRevision, sw, null);
                }
                return Outcome("error", "uia_invoke", s.ObservationRevision, sw, ex.Message);
            }
        }

        return Outcome("unsupported", "uia_invoke", s.ObservationRevision, sw, "InvokePattern is not supported on target control");
    }

    private UiActOutcome ExecFill(
        AttachedSession s,
        WinObservedElement summary,
        AutomationElement uiaEl,
        WinInputSource? input,
        string mode,
        Stopwatch sw)
    {
        var resolved = ResolveInput(input, summary.Redacted, out var errStatus, out var errMsg);
        if (resolved is null)
        {
            return Outcome(errStatus!, "secret_guard", s.ObservationRevision, sw, errMsg);
        }

        if (!string.Equals(mode, "keyboard", StringComparison.Ordinal)
            && uiaEl.TryGetCurrentPattern(ValuePattern.Pattern, out var vpObj) && vpObj is ValuePattern vp)
        {
            if (vp.Current.IsReadOnly)
            {
                return Outcome("disabled", "uia_value_pattern", s.ObservationRevision, sw, "ValuePattern target is read-only");
            }
            vp.SetValue(resolved);
            s.ObservationRevision++;
            return Outcome("performed", "uia_value_pattern", s.ObservationRevision, sw, "replaced field value via ValuePattern.SetValue");
        }

        // Fallback per Guide Section 8.9 (e.g., WPF PasswordBox deliberately omits ValuePattern): focus + Ctrl+A + Backspace + SendInput.
        if (_activeInputLeaseSessionId != s.SessionId || !Win32Native.EnsureForeground(s.Hwnd))
        {
            return Outcome("blocked", "win32_keyboard_replace", s.ObservationRevision, sw, "foreground window or input lease unavailable for keyboard replace");
        }
        if (!TryFocusKeyboardTarget(s.Hwnd, uiaEl))
        {
            return Outcome("blocked", "win32_keyboard_replace", s.ObservationRevision, sw, "keyboard target did not retain foreground focus");
        }
        s.ObservationRevision++;
        if (!Win32Native.SendSelectAllAndClear())
        {
            return Outcome("error", "win32_keyboard_replace", s.ObservationRevision, sw, "SendInput select-all/clear failed");
        }
        Thread.Sleep(15);
        if (!uiaEl.Current.HasKeyboardFocus || Win32Native.GetForegroundWindow() != s.Hwnd)
        {
            return Outcome("error", "win32_keyboard_replace", s.ObservationRevision, sw, "focus was lost after clearing, delivery uncertain");
        }
        if (!Win32Native.SendUnicodeString(resolved, summary.Redacted ?
            () => Win32Native.GetForegroundWindow() == s.Hwnd && uiaEl.Current.HasKeyboardFocus : null))
        {
            return Outcome("error", "win32_keyboard_replace", s.ObservationRevision, sw, "SendInput keyboard replace failed");
        }
        if (ReadPublicValue(uiaEl, summary) is not null && !WaitForPublicValue(s.Hwnd, uiaEl, summary, resolved))
        {
            return Outcome("error", "win32_keyboard_replace", s.ObservationRevision, sw, "keyboard replacement could not be verified");
        }
        return Outcome("performed", "win32_keyboard_replace", s.ObservationRevision, sw, "replaced field value via focused keyboard replacement");
    }

    private UiActOutcome ExecTypeText(
        AttachedSession s,
        WinObservedElement summary,
        AutomationElement uiaEl,
        WinInputSource? input,
        Stopwatch sw)
    {
        var resolved = ResolveInput(input, summary.Redacted, out var errStatus, out var errMsg);
        if (resolved is null)
        {
            return Outcome(errStatus!, "secret_guard", s.ObservationRevision, sw, errMsg);
        }
        if (_activeInputLeaseSessionId != s.SessionId || !Win32Native.EnsureForeground(s.Hwnd))
        {
            return Outcome("blocked", "win32_sendinput_type", s.ObservationRevision, sw, "foreground window or input lease unavailable");
        }

        if (!TryFocusKeyboardTarget(s.Hwnd, uiaEl))
        {
            return Outcome("blocked", "win32_sendinput_type", s.ObservationRevision, sw, "keyboard target did not retain foreground focus");
        }
        var previous = ReadPublicValue(uiaEl, summary);
        s.ObservationRevision++;
        if (!Win32Native.SendVirtualKey(Win32Native.VkEnd) || !Win32Native.SendUnicodeString(resolved))
        {
            return Outcome("error", "win32_sendinput_type", s.ObservationRevision, sw, "SendInput Unicode typing failed");
        }
        if (previous is not null && !WaitForPublicValue(s.Hwnd, uiaEl, summary, previous + resolved))
        {
            return Outcome("error", "win32_sendinput_type", s.ObservationRevision, sw, "typed value could not be verified, delivery uncertain");
        }
        return Outcome("performed", "win32_sendinput_type", s.ObservationRevision, sw, null);
    }

    private static string? ReadPublicValue(AutomationElement element, WinObservedElement summary)
    {
        if (summary.Redacted || !element.TryGetCurrentPattern(ValuePattern.Pattern, out var value))
        {
            return null;
        }
        return ((ValuePattern)value).Current.Value;
    }

    private static bool WaitForPublicValue(IntPtr hwnd, AutomationElement element, WinObservedElement summary, string expected)
    {
        var timer = Stopwatch.StartNew();
        do
        {
            if (Win32Native.GetForegroundWindow() != hwnd || !element.Current.HasKeyboardFocus)
            {
                return false;
            }
            if (string.Equals(ReadPublicValue(element, summary), expected, StringComparison.Ordinal))
            {
                return true;
            }
            Thread.Sleep(15);
        } while (timer.ElapsedMilliseconds < 750);
        return false;
    }

    private UiActOutcome ExecPressKey(
        AttachedSession s,
        AutomationElement uiaEl,
        string? keyName,
        Stopwatch sw)
    {
        if (_activeInputLeaseSessionId != s.SessionId || !Win32Native.EnsureForeground(s.Hwnd))
        {
            return Outcome("blocked", "win32_press_key", s.ObservationRevision, sw, "foreground window or input lease unavailable");
        }
        ushort? vk = (keyName ?? string.Empty).ToLowerInvariant() switch
        {
            "enter" => Win32Native.VkReturn,
            "tab" => Win32Native.VkTab,
            "escape" => Win32Native.VkEscape,
            "backspace" => Win32Native.VkBack,
            "space" => Win32Native.VkSpace,
            "arrow_down" => Win32Native.VkDown,
            "arrow_up" => Win32Native.VkUp,
            _ => null
        };
        if (!vk.HasValue)
        {
            return Outcome("unsupported", "win32_press_key", s.ObservationRevision, sw, $"disallowed key '{keyName}'");
        }

        if (!TryFocusKeyboardTarget(s.Hwnd, uiaEl))
        {
            return Outcome("blocked", "win32_press_key", s.ObservationRevision, sw, "keyboard target did not retain foreground focus");
        }
        if (!Win32Native.SendVirtualKey(vk.Value))
        {
            return Outcome("error", "win32_press_key", s.ObservationRevision, sw, "SendInput key dispatch failed");
        }
        Thread.Sleep(30);
        s.ObservationRevision++;
        return Outcome("performed", "win32_press_key", s.ObservationRevision, sw, null);
    }

    private static bool TryFocusKeyboardTarget(IntPtr hwnd, AutomationElement element)
    {
        if (!element.Current.HasKeyboardFocus)
        {
            element.SetFocus();
        }
        var wait = Stopwatch.StartNew();
        do
        {
            if (element.Current.HasKeyboardFocus && Win32Native.GetForegroundWindow() == hwnd)
            {
                return true;
            }
            Thread.Sleep(10);
        } while (wait.ElapsedMilliseconds < 250);
        return false;
    }

    private UiActOutcome ExecSelect(
        AttachedSession s,
        AutomationElement uiaEl,
        string? optionValue,
        Stopwatch sw)
    {
        if (string.IsNullOrWhiteSpace(optionValue))
        {
            return Outcome("invalid_option", "uia_select", s.ObservationRevision, sw, "option_value must not be empty");
        }

        ExpandCollapsePattern? exp = null;
        if (uiaEl.TryGetCurrentPattern(ExpandCollapsePattern.Pattern, out var expObj) && expObj is ExpandCollapsePattern ep)
        {
            exp = ep;
            exp.Expand();
            Thread.Sleep(35);
        }

        try
        {
            var itemCond = new PropertyCondition(AutomationElement.NameProperty, optionValue);
            var item = uiaEl.FindFirst(TreeScope.Descendants, itemCond);
            if (item is null)
            {
                return Outcome("invalid_option", "uia_select", s.ObservationRevision, sw, $"option '{optionValue}' not found");
            }
            if (item.TryGetCurrentPattern(SelectionItemPattern.Pattern, out var selObj) && selObj is SelectionItemPattern sp)
            {
                sp.Select();
                Thread.Sleep(20);
                s.ObservationRevision++;
                return Outcome("performed", "uia_selection_item", s.ObservationRevision, sw, null);
            }
            return Outcome("unsupported", "uia_select", s.ObservationRevision, sw, "option element does not support SelectionItemPattern");
        }
        finally
        {
            try
            {
                exp?.Collapse();
            }
            catch
            {
                // Ignore collapse errors on auto-closing ComboBox popups.
            }
        }
    }

    private UiActOutcome ExecSetChecked(
        AttachedSession s,
        AutomationElement uiaEl,
        bool desired,
        Stopwatch sw)
    {
        if (!uiaEl.TryGetCurrentPattern(TogglePattern.Pattern, out var togObj) || togObj is not TogglePattern tp)
        {
            return Outcome("unsupported", "uia_toggle", s.ObservationRevision, sw, "TogglePattern not supported");
        }

        var current = tp.Current.ToggleState == ToggleState.On;
        if (current != desired)
        {
            tp.Toggle();
            Thread.Sleep(20);
        }
        var verified = tp.Current.ToggleState == ToggleState.On;
        if (verified != desired)
        {
            return Outcome("error", "uia_toggle", s.ObservationRevision, sw, "toggle state did not reach desired value");
        }

        s.ObservationRevision++;
        return Outcome("performed", "uia_toggle", s.ObservationRevision, sw, null);
    }

    public UiWaitReport UiWait(UiWaitArgs args)
    {
        var sw = Stopwatch.StartNew();
        var s = VerifyLiveSession(args.SessionId);
        var budgetMs = Math.Clamp((int)args.TimeoutMs, 100, 25000);

        while (sw.ElapsedMilliseconds < budgetMs)
        {
            var (allElements, rawPairs, truncated, _, _, _) = ObserveSessionInternal(s);
            if (!truncated)
            {
                var matches = FilterMatches(rawPairs, args.Locator);
                var matched = args.Predicate switch
                {
                    "visible" => matches.Count == 1 && matches[0].Summary.Visible,
                    "hidden" => matches.Count == 0,
                    "enabled" => matches.Count == 1 && matches[0].Summary.Enabled,
                    "name_contains" => matches.Count == 1
                        && !matches[0].Summary.Redacted
                        && matches[0].Summary.Name is { } actualName
                        && args.Substring is { } expectedSub
                        && actualName.Contains(expectedSub, StringComparison.Ordinal),
                    _ => throw new InvalidOperationException($"unsupported wait predicate '{args.Predicate}'")
                };

                if (matched)
                {
                    s.ObservationRevision++;
                    s.Snapshots[s.ObservationRevision] = allElements;
                    return new UiWaitReport
                    {
                        SchemaVersion = 1,
                        Matched = true,
                        ObservationRevision = s.ObservationRevision,
                        ElapsedMs = (ulong)sw.ElapsedMilliseconds,
                        Error = null
                    };
                }
            }
            Thread.Sleep(45);
        }

        return new UiWaitReport
        {
            SchemaVersion = 1,
            Matched = false,
            ObservationRevision = s.ObservationRevision,
            ElapsedMs = (ulong)sw.ElapsedMilliseconds,
            Error = $"timed out waiting for predicate '{args.Predicate}'"
        };
    }

    public UiTrackReport UiTrack(UiTrackArgs args)
    {
        var s = VerifyLiveSession(args.SessionId);
        if (!s.Snapshots.TryGetValue(args.FromRevision, out var before))
        {
            throw new InvalidOperationException($"no snapshot stored for revision {args.FromRevision}");
        }
        var (after, _, _, _, _, _) = ObserveSessionInternal(s);
        s.Snapshots[s.ObservationRevision] = after;

        var bMap = before
            .Where(e => e.Visible && !string.IsNullOrWhiteSpace(e.AutomationId))
            .GroupBy(e => e.AutomationId!)
            .ToDictionary(g => g.Key, g => (g.First().Enabled, g.First().Name), StringComparer.Ordinal);
        var aMap = after
            .Where(e => e.Visible && !string.IsNullOrWhiteSpace(e.AutomationId))
            .GroupBy(e => e.AutomationId!)
            .ToDictionary(g => g.Key, g => (g.First().Enabled, g.First().Name), StringComparer.Ordinal);

        var added = aMap.Keys.Where(k => !bMap.ContainsKey(k)).OrderBy(k => k).ToList();
        var removed = bMap.Keys.Where(k => !aMap.ContainsKey(k)).OrderBy(k => k).ToList();
        var changed = aMap.Where(kv => bMap.TryGetValue(kv.Key, out var bv) && bv != kv.Value)
            .Select(kv => kv.Key)
            .OrderBy(k => k)
            .ToList();

        return new UiTrackReport
        {
            SchemaVersion = 1,
            FromRevision = args.FromRevision,
            ToRevision = s.ObservationRevision,
            AddedRefs = added,
            RemovedRefs = removed,
            ChangedRefs = changed
        };
    }

    private string? ResolveInput(WinInputSource? src, bool redacted, out string? errStatus, out string? errMsg)
    {
        errStatus = null;
        errMsg = null;
        if (src is null)
        {
            errStatus = "unsupported";
            errMsg = "missing input source";
            return null;
        }
        if (src.Literal is not null && src.SecretRef is not null)
        {
            errStatus = "unsupported";
            errMsg = "specify either literal or secret_ref, not both";
            return null;
        }

        string val;
        if (src.SecretRef is not null)
        {
            if (!_secrets.TryGetValue(src.SecretRef, out var resolved))
            {
                errStatus = "secret_policy_violation";
                errMsg = $"unknown secret_ref '{src.SecretRef}'";
                return null;
            }
            val = resolved;
        }
        else if (src.Literal is not null)
        {
            if (redacted)
            {
                errStatus = "secret_policy_violation";
                errMsg = "sensitive/password controls require a secret_ref and reject literal text";
                return null;
            }
            val = src.Literal;
        }
        else
        {
            errStatus = "unsupported";
            errMsg = "empty input source";
            return null;
        }

        if (val.Length > MaxInputChars)
        {
            errStatus = "unsupported";
            errMsg = "input exceeds maximum allowed length";
            return null;
        }
        return val;
    }

    private static bool IsSameOrDescendant(AutomationElement expectedTarget, AutomationElement? hit)
    {
        if (hit is null)
        {
            return false;
        }
        var cur = hit;
        var walker = TreeWalker.RawViewWalker;
        for (var depth = 0; depth < 8 && cur is not null; depth++)
        {
            if (AutomationElement.Equals(cur, expectedTarget))
            {
                return true;
            }
            try
            {
                cur = walker.GetParent(cur);
            }
            catch
            {
                break;
            }
        }
        return false;
    }

    private static StyleHelperSnapshot? TryQueryStyleHelper(string? pipeName, string? token)
    {
        if (string.IsNullOrWhiteSpace(pipeName) || string.IsNullOrWhiteSpace(token))
        {
            return null;
        }
        try
        {
            using var client = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.CurrentUserOnly);
            client.Connect(300);
            using var writer = new StreamWriter(client, new UTF8Encoding(false), 1024, leaveOpen: true) { AutoFlush = true };
            using var reader = new StreamReader(client, Encoding.UTF8, false, 4096, leaveOpen: true);
            var req = JsonSerializer.Serialize(new Dictionary<string, string>
            {
                ["token"] = token,
                ["command"] = "read_styles"
            });
            writer.WriteLine(req);
            var line = reader.ReadLine();
            if (string.IsNullOrWhiteSpace(line) || line.Contains("\"error\"", StringComparison.Ordinal))
            {
                return null;
            }
            return JsonSerializer.Deserialize<StyleHelperSnapshot>(line);
        }
        catch
        {
            return null;
        }
    }

    private static WinElementStyle UnknownExternalStyle() =>
        new WinElementStyle
        {
            Foreground = null,
            Background = null,
            FontFamily = new WinStyleField { Value = "unknown", Unit = "unknown", Provenance = "unknown" },
            FontSize = new WinStyleField { Value = "unknown", Unit = "unknown", Provenance = "unknown" },
            FontWeight = new WinStyleField { Value = "unknown", Unit = "unknown", Provenance = "unknown" },
            Padding = new WinStyleField { Value = "unknown", Unit = "unknown", Provenance = "unknown" }
        };

    private static string MapControlType(ControlType? ct)
    {
        if (ct == ControlType.Button) return "button";
        if (ct == ControlType.Edit) return "edit";
        if (ct == ControlType.ComboBox) return "combobox";
        if (ct == ControlType.CheckBox) return "checkbox";
        if (ct == ControlType.Text) return "text";
        if (ct == ControlType.Pane) return "pane";
        if (ct == ControlType.Window) return "window";
        if (ct == ControlType.ListItem) return "listitem";
        var progName = ct?.ProgrammaticName;
        return !string.IsNullOrEmpty(progName)
            ? progName.Replace("ControlType.", "").ToLowerInvariant()
            : "custom";
    }

    private static List<string> DetectPatterns(AutomationElement el)
    {
        var list = new List<string>();
        foreach (var pat in el.GetSupportedPatterns())
        {
            if (pat == InvokePattern.Pattern) list.Add("invoke");
            else if (pat == ValuePattern.Pattern) list.Add("value");
            else if (pat == TogglePattern.Pattern) list.Add("toggle");
            else if (pat == SelectionItemPattern.Pattern) list.Add("selection_item");
            else if (pat == ExpandCollapsePattern.Pattern) list.Add("expand_collapse");
            else if (pat == ScrollPattern.Pattern) list.Add("scroll");
        }
        return list;
    }

    private static bool IsSensitiveText(string? s)
    {
        if (string.IsNullOrEmpty(s))
        {
            return false;
        }
        var lower = s.ToLowerInvariant();
        return SensitiveKeywords.Any(kw => lower.Contains(kw, StringComparison.Ordinal));
    }

    private static void ValidateCaptureId(string captureId)
    {
        if (string.IsNullOrWhiteSpace(captureId) || captureId.Length > 64)
        {
            throw new InvalidOperationException("invalid capture_id length");
        }
        if (captureId.Any(ch => !(char.IsLetterOrDigit(ch) || ch == '-' || ch == '_')))
        {
            throw new InvalidOperationException("capture_id contains disallowed characters");
        }
    }

    private static void SaveBitmapAtomic(Bitmap bmp, string targetPath)
    {
        var tmp = $"{targetPath}.tmp.{Environment.ProcessId}";
        bmp.Save(tmp, ImageFormat.Png);
        File.Move(tmp, targetPath, overwrite: true);
    }

    private static UiActOutcome Outcome(string status, string method, ulong rev, Stopwatch sw, string? detail) =>
        new UiActOutcome
        {
            SchemaVersion = 1,
            Status = status,
            Method = method,
            ObservationRevision = rev,
            ElapsedMs = (ulong)sw.ElapsedMilliseconds,
            Detail = detail,
            Artifacts = new List<string>()
        };

    public void Dispose()
    {
        _staQueue.CompleteAdding();
        _staThread.Join(TimeSpan.FromMilliseconds(500));
        _staQueue.Dispose();
    }
}
