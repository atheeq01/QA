using System;
using System.Diagnostics;
using System.IO;
using System.Security.Cryptography;
using System.Threading;

namespace QaForge.WindowsMcp;

internal static class TkFixtureCheck
{
    public static object Run(bool wrongTotal)
    {
        var exe = Environment.GetEnvironmentVariable("QA_FORGE_TK_PYTHON_EXE");
        var expectedDigest = Environment.GetEnvironmentVariable("QA_FORGE_TK_PYTHON_SHA256");
        if (exe is null || !Path.IsPathFullyQualified(exe) || exe.StartsWith(@"\\", StringComparison.Ordinal)
            || !string.Equals(Path.GetFileName(exe), "python.exe", StringComparison.OrdinalIgnoreCase)
            || expectedDigest is null || expectedDigest.Length != 64)
        {
            throw new InvalidOperationException("Configure an approved local python.exe and its SHA-256 for the Tk fixture.");
        }
        exe = Path.GetFullPath(exe);
        using var executable = File.Open(exe, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (!string.Equals(Convert.ToHexString(SHA256.HashData(executable)), expectedDigest, StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidOperationException("Approved Python executable fingerprint did not match.");
        }
        using var source = typeof(TkFixtureCheck).Assembly.GetManifestResourceStream("QaForge.TkQuote.py")
            ?? throw new InvalidOperationException("Embedded Tk fixture missing from the Windows worker.");
        using var reader = new StreamReader(source);
        var token = Guid.NewGuid().ToString("N");
        var prefix = $"QA Forge Tk {token}: ";
        var startInfo = new ProcessStartInfo(exe)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            WorkingDirectory = Path.GetDirectoryName(exe)!,
        };
        foreach (var name in new[] { "TCL_LIBRARY", "TK_LIBRARY", "TCLLIBPATH", "TKPATH" })
        {
            startInfo.Environment.Remove(name);
        }
        startInfo.ArgumentList.Add("-I");
        startInfo.ArgumentList.Add("-B");
        startInfo.ArgumentList.Add("-S");
        startInfo.ArgumentList.Add("-c");
        startInfo.ArgumentList.Add(reader.ReadToEnd());
        startInfo.ArgumentList.Add(token);
        startInfo.ArgumentList.Add(wrongTotal ? "41" : "42");

        using var child = Process.Start(startInfo) ?? throw new InvalidOperationException("Python launch failed.");
        var childId = (uint)child.Id;
        try
        {
            var identity = Win32Native.QueryProcessStartTime100ns(childId)
                ?? throw new InvalidOperationException("Could not establish the Tk process creation time.");
            if (!string.Equals(child.MainModule?.FileName, exe, StringComparison.OrdinalIgnoreCase))
            {
                throw new InvalidOperationException("The Tk process executable did not match the approved interpreter.");
            }
            var startup = Stopwatch.StartNew();
            var hwnd = IntPtr.Zero;
            while (!child.HasExited && startup.ElapsedMilliseconds < 3500)
            {
                hwnd = Win32Native.FindMainVisibleWindow(childId);
                if (hwnd != IntPtr.Zero && Win32Native.ReadWindowTitle(hwnd) == prefix + "ready")
                {
                    break;
                }
                hwnd = IntPtr.Zero;
                Thread.Sleep(20);
            }
            if (hwnd == IntPtr.Zero || !Win32Native.EnsureForeground(hwnd, 800)
                || Win32Native.GetForegroundWindow() != hwnd
                || Win32Native.GetWindowThreadProcessId(hwnd, out var owner) == 0 || owner != childId
                || Win32Native.QueryProcessStartTime100ns(childId) != identity
                || Win32Native.ReadWindowTitle(hwnd) != prefix + "ready")
            {
                throw new InvalidOperationException("The approved Tk fixture did not establish a unique foreground target.");
            }
            if (!Win32Native.SendVirtualKey(Win32Native.VkSpace))
            {
                throw new InvalidOperationException("Tk fixture input delivery could not be confirmed.");
            }
            var observed = ReadQuote(childId, identity, hwnd, prefix);
            return new { pid = childId, expected = 42, observed, status = observed == 42 ? "passed" : observed is null ? "inconclusive" : "failed" };
        }
        finally
        {
            if (!child.HasExited)
            {
                child.Kill(entireProcessTree: true);
            }
            if (!child.WaitForExit(2000))
            {
                throw new InvalidOperationException("Could not confirm Tk fixture cleanup.");
            }
        }
    }

    private static int? ReadQuote(uint pid, ulong identity, IntPtr hwnd, string prefix)
    {
        var timer = Stopwatch.StartNew();
        while (timer.ElapsedMilliseconds < 1500)
        {
            if (Win32Native.GetWindowThreadProcessId(hwnd, out var owner) == 0 || owner != pid
                || Win32Native.QueryProcessStartTime100ns(pid) != identity)
            {
                return null;
            }
            var title = Win32Native.ReadWindowTitle(hwnd);
            if (title.StartsWith(prefix, StringComparison.Ordinal)
                && int.TryParse(title.AsSpan(prefix.Length), out var amount))
            {
                return amount;
            }
            Thread.Sleep(20);
        }
        return null;
    }
}
