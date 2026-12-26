# Times what a person sees, in any app: records a window's picture and reports when it stops changing.
Add-Type @'
using System; using System.Collections.Generic; using System.Diagnostics; using System.Linq; using System.Runtime.InteropServices; using System.Threading;
public class Screen {
  delegate bool E(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(E e, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("gdi32.dll")] static extern IntPtr CreateCompatibleDC(IntPtr d);
  [DllImport("gdi32.dll")] static extern IntPtr CreateDIBSection(IntPtr d, ref B b, uint u, out IntPtr bits, IntPtr s, uint o);
  [DllImport("gdi32.dll")] static extern IntPtr SelectObject(IntPtr d, IntPtr o);
  [DllImport("gdi32.dll")] static extern bool DeleteObject(IntPtr o);
  [DllImport("gdi32.dll")] static extern bool DeleteDC(IntPtr d);
  [StructLayout(LayoutKind.Sequential)] struct R { public int L, T, Rt, B; }
  [StructLayout(LayoutKind.Sequential)] struct B { public int size, w, h; public short planes, bpp; public int comp, img, x, y, used, imp; }
  public static IntPtr Of(int pid) { IntPtr f = IntPtr.Zero; EnumWindows((h, l) => { uint p; R r; GetWindowThreadProcessId(h, out p); if (p != pid || !IsWindowVisible(h)) return true; GetWindowRect(h, out r); if (r.Rt - r.L < 300) return true; f = h; return false; }, IntPtr.Zero); return f; }
  [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  public static void Size(IntPtr h, int w, int t) { SetThreadDpiAwarenessContext((IntPtr)(-4)); SetWindowPos(h, IntPtr.Zero, 0, 0, w, t, 0x16); }
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(P p);
  [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint f);
  [StructLayout(LayoutKind.Sequential)] struct P { public int X, Y; }
  // Front = has the focus. Otherwise how many of five points in the window are not covered by another one.
  public static string Seen(IntPtr h) { if (GetForegroundWindow() == h) return "front"; R r; GetWindowRect(h, out r); int n = 0;
    for (int i = 1; i < 6; i++) if (GetAncestor(WindowFromPoint(new P { X = r.L + (r.Rt - r.L) * i / 6, Y = r.T + (r.B - r.T) * i / 6 }), 2) == h) n++; return n + "/5"; }
  static IntPtr At(IntPtr h, double x, double y) { double s = GetDpiForWindow(h) / 96.0; return (IntPtr)(((int)(y * s) << 16) | ((int)(x * s) & 0xFFFF)); }
  public static void Click(IntPtr h, double x, double y) { SetThreadDpiAwarenessContext((IntPtr)(-4)); var l = At(h, x, y);
    PostMessageW(h, 0x200, IntPtr.Zero, l); PostMessageW(h, 0x201, (IntPtr)1, l); PostMessageW(h, 0x202, IntPtr.Zero, l); }
  public static void Type(IntPtr h, string t) { foreach (char c in t) PostMessageW(h, 0x102, (IntPtr)c, (IntPtr)1); }
  public class Result { public double Window, First, Settled; public int Frames; public string Steps; }
  // The window is kept above others: programs like GitHub Desktop stop drawing while covered.
  // Records for `ms` after `clock` started. Settled = first frame from which every later one looks like the last.
  // Only rows above `bottom` count. The top 100 pixels (toolbars) are ignored, and so is a difference under 0.05% of the area (a blinking caret).
  public static Result Record(Stopwatch clock, int pid, int ms, int bottom = 9999) {
    SetThreadDpiAwarenessContext((IntPtr)(-4)); var res = new Result(); IntPtr h;
    while ((h = Of(pid)) == IntPtr.Zero) { if (clock.ElapsedMilliseconds > 30000) throw new Exception("no window"); Thread.Sleep(1); }
    res.Window = clock.Elapsed.TotalMilliseconds; R r; SetWindowPos(h, (IntPtr)(-1), 0, 0, 0, 0, 0x13); GetWindowRect(h, out r); int w = r.Rt - r.L, t = r.B - r.T; int seen = Math.Min(t - 12, bottom);
    var bi = new B { size = 40, w = w, h = -t, planes = 1, bpp = 32 }; IntPtr bits, dc = CreateCompatibleDC(IntPtr.Zero), bmp = CreateDIBSection(dc, ref bi, 0, out bits, IntPtr.Zero, 0), old = SelectObject(dc, bmp);
    var times = new List<double>(); var frames = new List<byte[]>(); var row = new byte[w * 4]; int cols = (w - 24) / 3, rows = (seen - 100) / 3;
    while (clock.ElapsedMilliseconds < ms) { PrintWindow(h, dc, 2); double at = clock.Elapsed.TotalMilliseconds; var f = new byte[cols * rows];
      for (int y = 0; y < rows; y++) { Marshal.Copy(bits + (100 + y * 3) * w * 4, row, 0, row.Length); for (int x = 0; x < cols; x++) f[y * cols + x] = row[(12 + x * 3) * 4 + 1]; }
      times.Add(at); frames.Add(f); Thread.Sleep(5); }
    SelectObject(dc, old); DeleteObject(bmp); DeleteDC(dc);
    var last = frames[frames.Count - 1]; double limit = last.Length * 0.0005; res.Settled = times[0]; res.Frames = frames.Count; var steps = new List<string>(); int before = -1;
    for (int i = 0; i < frames.Count; i++) { int d = 0, x0 = cols, x1 = 0, y0 = rows, y1 = 0; var f = frames[i]; for (int k = 0; k < f.Length; k++) if (Math.Abs(f[k] - last[k]) > 16) { d++; int x = k % cols, y = k / cols; x0 = Math.Min(x0, x); x1 = Math.Max(x1, x); y0 = Math.Min(y0, y); y1 = Math.Max(y1, y); }
      if (d > limit && i + 1 < frames.Count) res.Settled = times[i + 1]; if (Math.Abs(d - before) > limit / 4) steps.Add(string.Format("{0:0}:{1:0.00}%[{2},{3}-{4},{5}]", times[i], 100.0 * d / f.Length, 12 + x0 * 3, 100 + y0 * 3, 12 + x1 * 3, 100 + y1 * 3)); before = d; }
    res.Steps = string.Join(" ", steps); return res; }
}
public class Quiet {
  [StructLayout(LayoutKind.Sequential)] struct P { public int X, Y; }
  [DllImport("user32.dll")] static extern bool GetCursorPos(out P p);
  static readonly Stopwatch still = Stopwatch.StartNew(); static P at;
  static Quiet() { GetCursorPos(out at); var t = new Thread(() => { while (true) { P p; if (GetCursorPos(out p) && (Math.Abs(p.X - at.X) > 3 || Math.Abs(p.Y - at.Y) > 3)) { at = p; still.Restart(); } Thread.Sleep(40); } }); t.IsBackground = true; t.Start(); }
  [DllImport("kernel32.dll")] static extern bool GetSystemTimes(out long i, out long k, out long u);
  [DllImport("kernel32.dll")] static extern uint SetThreadExecutionState(uint f);
  // Keeps the display on until this script ends; no setting is changed.
  public static void StayAwake() { SetThreadExecutionState(0x80000003); }
  // Seconds since the pointer moved, as far as this script has seen. Windows' own idle time is no use here: some devices
  // and tools report input all the time. The scripts never move the pointer themselves.
  public static double Idle() { return still.Elapsed.TotalSeconds; }
  // Processor use in percent over the next `ms`.
  public static double Load(int ms) { long i, k, u, i2, k2, u2; GetSystemTimes(out i, out k, out u); Thread.Sleep(ms); GetSystemTimes(out i2, out k2, out u2); double all = k2 - k + u2 - u; return 100 * (all - (i2 - i)) / all; }
}
'@
