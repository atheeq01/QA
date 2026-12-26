using System;
#if DEBUG && QA_STYLE_HELPER
using System.Collections.Generic;
using System.IO;
using System.IO.Pipes;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using WinForms = System.Windows.Forms;
using Wpf = System.Windows;
using WpfControls = System.Windows.Controls;
using WpfMedia = System.Windows.Media;
#endif

namespace QaForge.DesktopStyleHelper;

/// <summary>
/// Entry point called by approved synthetic WinForms/WPF fixtures.
/// In Release builds (when QA_STYLE_HELPER is undefined), all named-pipe and runtime style inspection code
/// is completely compiled out of the assembly (Guide Section 8.8).
/// </summary>
public static class StyleHelperBootstrap
{
    public static IDisposable? TryStartWinForms(object rootForm)
    {
#if DEBUG && QA_STYLE_HELPER
        if (rootForm is WinForms.Form form)
        {
            return QaForgeStylePipeServer.TryStartForWinForms(form);
        }
#endif
        return null;
    }

    public static IDisposable? TryStartWpf(object rootWindow)
    {
#if DEBUG && QA_STYLE_HELPER
        if (rootWindow is Wpf.Window window)
        {
            return QaForgeStylePipeServer.TryStartForWpf(window);
        }
#endif
        return null;
    }
}

#if DEBUG && QA_STYLE_HELPER
public sealed class QaForgeStylePipeServer : IDisposable
{
    private const int MaxRequestBytes = 8192;
    private static readonly string[] SensitiveKeywords =
    {
        "password", "passwd", "secret", "token", "api-key", "apikey", "credential", "ssn", "pin"
    };

    private readonly string _pipeName;
    private readonly byte[] _expectedTokenBytes;
    private readonly Func<string> _snapshotBuilder;
    private readonly CancellationTokenSource _cts = new CancellationTokenSource();
    private readonly Task _acceptLoop;

    private QaForgeStylePipeServer(string pipeName, string token, Func<string> snapshotBuilder)
    {
        _pipeName = pipeName;
        _expectedTokenBytes = Encoding.UTF8.GetBytes(token);
        _snapshotBuilder = snapshotBuilder;
        _acceptLoop = Task.Run(RunLoopAsync);
    }

    public static IDisposable? TryStartForWinForms(WinForms.Form form)
    {
        var (pipe, token) = ReadEnvCredentials();
        if (pipe is null || token is null)
        {
            return null;
        }

        return new QaForgeStylePipeServer(pipe, token, () =>
        {
            if (form.IsDisposed || !form.IsHandleCreated)
            {
                return BuildPayload("winforms", new List<Dictionary<string, object?>>());
            }
            return (string)form.Invoke(new Func<string>(() =>
            {
                var list = new List<Dictionary<string, object?>>();
                CollectWinFormsControls(form, list);
                return BuildPayload("winforms", list);
            }));
        });
    }

    public static IDisposable? TryStartForWpf(Wpf.Window window)
    {
        var (pipe, token) = ReadEnvCredentials();
        if (pipe is null || token is null)
        {
            return null;
        }

        return new QaForgeStylePipeServer(pipe, token, () =>
        {
            return window.Dispatcher.Invoke(() =>
            {
                var list = new List<Dictionary<string, object?>>();
                CollectWpfElements(window, list);
                return BuildPayload("wpf", list);
            });
        });
    }

    private static (string? Pipe, string? Token) ReadEnvCredentials()
    {
        var pipe = Environment.GetEnvironmentVariable("QA_STYLE_HELPER_PIPE");
        var token = Environment.GetEnvironmentVariable("QA_STYLE_HELPER_TOKEN");
        if (string.IsNullOrWhiteSpace(pipe) || string.IsNullOrWhiteSpace(token))
        {
            return (null, null);
        }
        return (pipe.Trim(), token.Trim());
    }

    private async Task RunLoopAsync()
    {
        while (!_cts.IsCancellationRequested)
        {
            try
            {
                using var server = new NamedPipeServerStream(
                    _pipeName,
                    PipeDirection.InOut,
                    1,
                    PipeTransmissionMode.Byte,
                    PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);

                await server.WaitForConnectionAsync(_cts.Token).ConfigureAwait(false);
                using var reader = new StreamReader(server, Encoding.UTF8, false, 1024, leaveOpen: true);
                using var writer = new StreamWriter(server, new UTF8Encoding(false), 1024, leaveOpen: true)
                {
                    AutoFlush = true
                };

                var sb = new StringBuilder();
                var buf = new char[1];
                var tooLong = false;
                while (await reader.ReadAsync(buf, _cts.Token).ConfigureAwait(false) > 0)
                {
                    if (buf[0] == '\n') break;
                    if (buf[0] == '\r') continue;
                    if (sb.Length >= MaxRequestBytes)
                    {
                        tooLong = true;
                        break;
                    }
                    sb.Append(buf[0]);
                }
                var line = tooLong || sb.Length == 0 ? null : sb.ToString();
                if (line is null)
                {
                    await writer.WriteLineAsync("{\"error\":\"invalid_request\"}").ConfigureAwait(false);
                    continue;
                }

                using var doc = JsonDocument.Parse(line);
                var root = doc.RootElement;
                var providedToken = root.TryGetProperty("token", out var tokProp) && tokProp.ValueKind == JsonValueKind.String
                    ? tokProp.GetString() ?? string.Empty
                    : string.Empty;
                var cmd = root.TryGetProperty("command", out var cmdProp) && cmdProp.ValueKind == JsonValueKind.String
                    ? cmdProp.GetString() ?? string.Empty
                    : string.Empty;

                if (!CryptographicOperations.FixedTimeEquals(
                        Encoding.UTF8.GetBytes(providedToken),
                        _expectedTokenBytes))
                {
                    await writer.WriteLineAsync("{\"error\":\"unauthorized\"}").ConfigureAwait(false);
                    continue;
                }

                if (!string.Equals(cmd, "read_styles", StringComparison.Ordinal))
                {
                    await writer.WriteLineAsync("{\"error\":\"unsupported_command\"}").ConfigureAwait(false);
                    continue;
                }

                var payload = _snapshotBuilder();
                await writer.WriteLineAsync(payload).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                break;
            }
            catch
            {
                await Task.Delay(25).ConfigureAwait(false);
            }
        }
    }

    private static bool IsSensitive(string? id, string? name)
    {
        foreach (var candidate in new[] { id, name })
        {
            if (string.IsNullOrEmpty(candidate))
            {
                continue;
            }
            var lower = candidate.ToLowerInvariant();
            foreach (var kw in SensitiveKeywords)
            {
                if (lower.Contains(kw, StringComparison.Ordinal))
                {
                    return true;
                }
            }
        }
        return false;
    }

    private static Dictionary<string, object?> StyleField(string val, string unit) =>
        new Dictionary<string, object?>
        {
            ["value"] = val,
            ["unit"] = unit,
            ["provenance"] = "runtime_property"
        };

    private static string ColorToHex(System.Drawing.Color c) =>
        $"#{c.R:X2}{c.G:X2}{c.B:X2}";

    private static string? BrushToHex(WpfMedia.Brush? brush)
    {
        if (brush is WpfMedia.SolidColorBrush scb)
        {
            var c = scb.Color;
            return $"#{c.R:X2}{c.G:X2}{c.B:X2}";
        }
        return null;
    }

    private static void CollectWinFormsControls(WinForms.Control parent, List<Dictionary<string, object?>> list)
    {
        foreach (WinForms.Control ctrl in parent.Controls)
        {
            if (!ctrl.Visible || list.Count >= 64)
            {
                continue;
            }

            var isPwd = ctrl is WinForms.TextBox tb && tb.UseSystemPasswordChar;
            var id = ctrl.Name;
            if (!string.IsNullOrWhiteSpace(id) && !isPwd && !IsSensitive(id, ctrl.AccessibleName))
            {
                var p = ctrl.Padding;
                var weight = ctrl.Font.Bold ? "700" : "400";
                list.Add(new Dictionary<string, object?>
                {
                    ["automation_id"] = id,
                    ["foreground"] = StyleField(ColorToHex(ctrl.ForeColor), "hex_rgb"),
                    ["background"] = StyleField(ColorToHex(ctrl.BackColor), "hex_rgb"),
                    ["font_family"] = StyleField(ctrl.Font.FontFamily.Name, "font_family"),
                    ["font_size"] = StyleField(ctrl.Font.SizeInPoints.ToString("0.##", System.Globalization.CultureInfo.InvariantCulture), "pt"),
                    ["font_weight"] = StyleField(weight, "css_weight"),
                    ["padding"] = StyleField($"{p.Top},{p.Right},{p.Bottom},{p.Left}", "px")
                });
            }

            if (ctrl.HasChildren)
            {
                CollectWinFormsControls(ctrl, list);
            }
        }
    }

    private static void CollectWpfElements(Wpf.DependencyObject parent, List<Dictionary<string, object?>> list)
    {
        var count = WpfMedia.VisualTreeHelper.GetChildrenCount(parent);
        for (var i = 0; i < count; i++)
        {
            if (list.Count >= 64)
            {
                return;
            }
            var child = WpfMedia.VisualTreeHelper.GetChild(parent, i);
            if (child is Wpf.UIElement uie && uie.Visibility != Wpf.Visibility.Visible)
            {
                continue;
            }

            if (child is Wpf.FrameworkElement fe)
            {
                var id = Wpf.Automation.AutomationProperties.GetAutomationId(fe);
                if (string.IsNullOrWhiteSpace(id))
                {
                    id = fe.Name;
                }
                var name = Wpf.Automation.AutomationProperties.GetName(fe);
                var isPwd = fe is WpfControls.PasswordBox;

                if (!string.IsNullOrWhiteSpace(id) && !isPwd && !IsSensitive(id, name))
                {
                    string? fg = null;
                    string? bg = null;
                    string family = "Segoe UI";
                    string size = "12";
                    string weight = "400";
                    string pad = "0,0,0,0";

                    if (fe is WpfControls.Control ctrl)
                    {
                        fg = BrushToHex(ctrl.Foreground);
                        bg = BrushToHex(ctrl.Background);
                        family = ctrl.FontFamily.Source;
                        size = ctrl.FontSize.ToString("0.##", System.Globalization.CultureInfo.InvariantCulture);
                        weight = ctrl.FontWeight == Wpf.FontWeights.Bold ? "700" : "400";
                        var p = ctrl.Padding;
                        pad = $"{p.Top:0.##},{p.Right:0.##},{p.Bottom:0.##},{p.Left:0.##}";
                    }
                    else if (fe is WpfControls.TextBlock tb)
                    {
                        fg = BrushToHex(tb.Foreground);
                        bg = BrushToHex(tb.Background);
                        family = tb.FontFamily.Source;
                        size = tb.FontSize.ToString("0.##", System.Globalization.CultureInfo.InvariantCulture);
                        weight = tb.FontWeight == Wpf.FontWeights.Bold ? "700" : "400";
                        var p = tb.Padding;
                        pad = $"{p.Top:0.##},{p.Right:0.##},{p.Bottom:0.##},{p.Left:0.##}";
                    }

                    list.Add(new Dictionary<string, object?>
                    {
                        ["automation_id"] = id,
                        ["foreground"] = fg is not null ? StyleField(fg, "hex_rgb") : null,
                        ["background"] = bg is not null ? StyleField(bg, "hex_rgb") : null,
                        ["font_family"] = StyleField(family, "font_family"),
                        ["font_size"] = StyleField(size, "dip"),
                        ["font_weight"] = StyleField(weight, "css_weight"),
                        ["padding"] = StyleField(pad, "dip")
                    });
                }
            }

            CollectWpfElements(child, list);
        }
    }

    private static string BuildPayload(string toolkit, List<Dictionary<string, object?>> controls)
    {
        var doc = new Dictionary<string, object?>
        {
            ["schema_version"] = 1,
            ["pid"] = Environment.ProcessId,
            ["toolkit"] = toolkit,
            ["controls"] = controls
        };
        return JsonSerializer.Serialize(doc);
    }

    public void Dispose()
    {
        _cts.Cancel();
        try
        {
            _acceptLoop.Wait(TimeSpan.FromMilliseconds(150));
        }
        catch
        {
            // Ignore shutdown cancellation.
        }
        _cts.Dispose();
    }
}
#endif
