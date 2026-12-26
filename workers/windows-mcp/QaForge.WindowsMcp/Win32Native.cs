using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace QaForge.WindowsMcp;

internal static class Win32Native
{
    private const uint ProcessQueryLimitedInformation = 0x1000;
    private const int SwRestore = 9;
    private const uint PwRenderFullContent = 0x00000002;
    private const int Srccopy = 0x00CC0020;

    private const uint InputMouse = 0;
    private const uint InputKeyboard = 1;
    private const uint MouseEventfLeftDown = 0x0002;
    private const uint MouseEventfLeftUp = 0x0004;
    private const uint MouseEventfWheel = 0x0800;
    private const uint KeyEventfKeyUp = 0x0002;
    private const uint KeyEventfUnicode = 0x0004;

    public const ushort VkBack = 0x08;
    public const ushort VkTab = 0x09;
    public const ushort VkReturn = 0x0D;
    public const ushort VkControl = 0x11;
    public const ushort VkEscape = 0x1B;
    public const ushort VkSpace = 0x20;
    public const ushort VkEnd = 0x23;
    public const ushort VkUp = 0x26;
    public const ushort VkDown = 0x28;
    public const ushort VkA = 0x41;

    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential)]
    public struct FileTime
    {
        public uint dwLowDateTime;
        public uint dwHighDateTime;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct Rect
    {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
        public int Width => Right - Left;
        public int Height => Bottom - Top;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct InputUnion
    {
        public uint Type;
        public InputData Data;
    }

    [StructLayout(LayoutKind.Explicit)]
    private struct InputData
    {
        [FieldOffset(0)]
        public MouseInput Mouse;

        [FieldOffset(0)]
        public KeybdInput Keyboard;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MouseInput
    {
        public int dx;
        public int dy;
        public uint mouseData;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct KeybdInput
    {
        public ushort wVk;
        public ushort wScan;
        public uint dwFlags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint access, bool inheritHandle, uint processId);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr handle);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetProcessTimes(
        IntPtr hProcess,
        out FileTime creationTime,
        out FileTime exitTime,
        out FileTime kernelTime,
        out FileTime userTime);

    [DllImport("user32.dll")]
    public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll")]
    public static extern bool IsWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool IsIconic(IntPtr hWnd);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool GetWindowRect(IntPtr hWnd, out Rect lpRect);

    [DllImport("user32.dll")]
    public static extern uint GetDpiForWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll")]
    public static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool BringWindowToTop(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll")]
    private static extern int GetSystemMetrics(int index);

    [DllImport("user32.dll")]
    public static extern bool PrintWindow(IntPtr hwnd, IntPtr hdcBlt, uint nFlags);

    public const uint BmClick = 0x00F5;

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool PostMessage(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();

    [DllImport("user32.dll")]
    private static extern IntPtr GetDC(IntPtr hWnd);

    [DllImport("user32.dll")]
    private static extern int ReleaseDC(IntPtr hWnd, IntPtr hDC);

    [DllImport("gdi32.dll")]
    private static extern bool BitBlt(
        IntPtr hdcDest, int xDest, int yDest, int w, int h,
        IntPtr hdcSrc, int xSrc, int ySrc, int rop);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint SendInput(uint nInputs, InputUnion[] pInputs, int cbSize);

    public static ulong? QueryProcessStartTime100ns(uint pid)
    {
        var h = OpenProcess(ProcessQueryLimitedInformation, false, pid);
        if (h == IntPtr.Zero)
        {
            return null;
        }
        try
        {
            if (!GetProcessTimes(h, out var creation, out _, out _, out _))
            {
                return null;
            }
            return ((ulong)creation.dwHighDateTime << 32) | creation.dwLowDateTime;
        }
        finally
        {
            CloseHandle(h);
        }
    }

    public static string ReadWindowTitle(IntPtr hWnd)
    {
        var sb = new StringBuilder(256);
        var len = GetWindowText(hWnd, sb, sb.Capacity);
        return len > 0 ? sb.ToString(0, len) : string.Empty;
    }

    public static IntPtr FindMainVisibleWindow(uint pid)
    {
        var found = IntPtr.Zero;
        EnumWindows((hWnd, _) =>
        {
            GetWindowThreadProcessId(hWnd, out var ownerPid);
            if (ownerPid == pid && IsWindowVisible(hWnd))
            {
                var title = ReadWindowTitle(hWnd);
                if (!string.IsNullOrWhiteSpace(title))
                {
                    found = hWnd;
                    return false;
                }
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static bool EnsureForeground(IntPtr hWnd, int timeoutMs = 1500)
    {
        if (IsIconic(hWnd))
        {
            ShowWindow(hWnd, SwRestore);
        }
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < timeoutMs)
        {
            if (GetForegroundWindow() == hWnd)
            {
                return true;
            }
            BringWindowToTop(hWnd);
            SetForegroundWindow(hWnd);
            if (GetForegroundWindow() == hWnd)
            {
                return true;
            }
            var fg = GetForegroundWindow();
            var fgThread = fg != IntPtr.Zero ? GetWindowThreadProcessId(fg, out _) : 0;
            var curThread = GetCurrentThreadId();
            if (fgThread != 0 && fgThread != curThread && AttachThreadInput(curThread, fgThread, true))
            {
                try
                {
                    BringWindowToTop(hWnd);
                    SetForegroundWindow(hWnd);
                }
                finally
                {
                    AttachThreadInput(curThread, fgThread, false);
                }
                if (GetForegroundWindow() == hWnd)
                {
                    return true;
                }
            }
            Thread.Sleep(25);
        }
        return GetForegroundWindow() == hWnd;
    }

    public static Bitmap CaptureWindowBitmap(IntPtr hWnd, out Rect rect)
    {
        if (!GetWindowRect(hWnd, out rect) || rect.Width <= 0 || rect.Height <= 0)
        {
            throw new InvalidOperationException("window rectangle is empty or unavailable");
        }

        var bmp = new Bitmap(rect.Width, rect.Height, PixelFormat.Format32bppArgb);
        using var g = Graphics.FromImage(bmp);
        var hdc = g.GetHdc();
        var printed = false;
        try
        {
            printed = PrintWindow(hWnd, hdc, PwRenderFullContent);
            if (!printed)
            {
                var screenDc = GetDC(IntPtr.Zero);
                if (screenDc != IntPtr.Zero)
                {
                    try
                    {
                        printed = BitBlt(hdc, 0, 0, rect.Width, rect.Height, screenDc, rect.Left, rect.Top, Srccopy);
                    }
                    finally
                    {
                        ReleaseDC(IntPtr.Zero, screenDc);
                    }
                }
            }
        }
        finally
        {
            g.ReleaseHdc(hdc);
        }

        if (!printed)
        {
            bmp.Dispose();
            throw new InvalidOperationException("failed capturing window pixels via PrintWindow/BitBlt");
        }
        return bmp;
    }

    public static bool ClickScreenPoint(int screenX, int screenY)
    {
        // Send the absolute move and button events as one input batch.
        var width = GetSystemMetrics(78); // SM_CXVIRTUALSCREEN
        var height = GetSystemMetrics(79); // SM_CYVIRTUALSCREEN
        var x = screenX - GetSystemMetrics(76); // SM_XVIRTUALSCREEN
        var y = screenY - GetSystemMetrics(77); // SM_YVIRTUALSCREEN
        if (x < 0 || x >= width || y < 0 || y >= height)
            return false;
        var inputs = new[]
        {
            new InputUnion
            {
                Type = InputMouse,
                Data = new InputData { Mouse = new MouseInput {
                    dx = (int)((2L * x + 1) * 32768 / width),
                    dy = (int)((2L * y + 1) * 32768 / height),
                    dwFlags = 0x8000 | 0x4000 | 0x0001 // ABSOLUTE | VIRTUALDESK | MOVE
                } }
            },
            new InputUnion
            {
                Type = InputMouse,
                Data = new InputData { Mouse = new MouseInput { dwFlags = MouseEventfLeftDown } }
            },
            new InputUnion
            {
                Type = InputMouse,
                Data = new InputData { Mouse = new MouseInput { dwFlags = MouseEventfLeftUp } }
            }
        };
        return SendInput((uint)inputs.Length, inputs, Marshal.SizeOf<InputUnion>()) == inputs.Length;
    }

    public static bool ScrollWheel(int deltaY)
    {
        var wheelDelta = unchecked((uint)(-deltaY));
        var inputs = new[]
        {
            new InputUnion
            {
                Type = InputMouse,
                Data = new InputData
                {
                    Mouse = new MouseInput { mouseData = wheelDelta, dwFlags = MouseEventfWheel }
                }
            }
        };
        return SendInput(1, inputs, Marshal.SizeOf<InputUnion>()) == 1;
    }

    public static bool SendVirtualKey(ushort vk)
    {
        var inputs = new[]
        {
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = vk, dwFlags = 0 } }
            },
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = vk, dwFlags = KeyEventfKeyUp } }
            }
        };
        return SendInput(2, inputs, Marshal.SizeOf<InputUnion>()) == 2;
    }

    public static bool SendSelectAllAndClear()
    {
        var inputs = new[]
        {
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = VkControl, dwFlags = 0 } }
            },
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = VkA, dwFlags = 0 } }
            },
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = VkA, dwFlags = KeyEventfKeyUp } }
            },
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = VkControl, dwFlags = KeyEventfKeyUp } }
            },
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = VkBack, dwFlags = 0 } }
            },
            new InputUnion
            {
                Type = InputKeyboard,
                Data = new InputData { Keyboard = new KeybdInput { wVk = VkBack, dwFlags = KeyEventfKeyUp } }
            }
        };
        return SendInput((uint)inputs.Length, inputs, Marshal.SizeOf<InputUnion>()) == inputs.Length;
    }

    public static bool SendUnicodeString(string text, Func<bool>? verifyFocus = null)
    {
        if (text.Length == 0)
        {
            return true;
        }
        var inputs = new InputUnion[verifyFocus is null ? text.Length * 2 : 2];
        var inputSize = Marshal.SizeOf<InputUnion>();
        for (var index = 0; index < text.Length; index++)
        {
            var key = text[index] == ' '
                ? new KeybdInput { wVk = VkSpace }
                : new KeybdInput { wScan = text[index], dwFlags = KeyEventfUnicode };
            var offset = verifyFocus is null ? index * 2 : 0;
            inputs[offset] = new InputUnion { Type = InputKeyboard, Data = new InputData { Keyboard = key } };
            key.dwFlags |= KeyEventfKeyUp;
            inputs[offset + 1] = new InputUnion { Type = InputKeyboard, Data = new InputData { Keyboard = key } };
            if (verifyFocus is not null)
            {
                if (!verifyFocus() || SendInput(2, inputs, inputSize) != 2)
                {
                    return false;
                }
                Thread.Sleep(5);
            }
        }
        return verifyFocus is not null || SendInput((uint)inputs.Length, inputs, inputSize) == inputs.Length;
    }
}
