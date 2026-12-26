# Helpers for driving one BloodGit window with posted messages (dot-source this file).
Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Text; using System.Collections.Generic; using System.Runtime.InteropServices;
public class Ui {
  public delegate bool E(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, string l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr h, E e, IntPtr l);
  [DllImport("user32.dll")] public static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
  [StructLayout(LayoutKind.Sequential)] struct R { public int L, T, Rt, B; }
  // Without this Windows rescales the coordinates of posted mouse messages.
  public static void Aware() { SetThreadDpiAwarenessContext((IntPtr)(-4)); }
  public static void Cmd(IntPtr h, int id) { PostMessageW(h, 0x111, (IntPtr)id, IntPtr.Zero); }
  public static void Click(IntPtr h, double x, double y) { double s = GetDpiForWindow(h) / 96.0; IntPtr l = (IntPtr)(((int)(y*s) << 16) | ((int)(x*s) & 0xFFFF));
    PostMessageW(h, 0x201, (IntPtr)1, l); PostMessageW(h, 0x202, IntPtr.Zero, l); }
  public static void Drag(IntPtr h, double x, double y, double y2) { double s = GetDpiForWindow(h) / 96.0; Func<double,IntPtr> l = v => (IntPtr)(((int)(v*s) << 16) | ((int)(x*s) & 0xFFFF));
    PostMessageW(h, 0x201, (IntPtr)1, l(y)); PostMessageW(h, 0x200, (IntPtr)1, l(y2)); PostMessageW(h, 0x202, IntPtr.Zero, l(y2)); }
  public static void Key(IntPtr h, int vk) { PostMessageW(h, 0x100, (IntPtr)vk, IntPtr.Zero); }
  public static void Text(IntPtr h, int id, string t) { EnumChildWindows(h, (c, l) => { if (GetDlgCtrlID(c) == id) SendMessageW(c, 0xC, IntPtr.Zero, t); return true; }, IntPtr.Zero); }
  public static void Shot(IntPtr h, string p) { R r; GetWindowRect(h, out r);
    using (var b = new Bitmap(r.Rt - r.L, r.B - r.T)) { using (var g = Graphics.FromImage(b)) { var d = g.GetHdc(); PrintWindow(h, d, 2); g.ReleaseHdc(d); } b.Save(p); } }
}
"@
[Ui]::Aware()
# Places screenshots side by side at reduced size, for review.
function Sheet([string[]]$Files, [string]$Out, [double]$Scale = 0.62, [int]$Columns = 2) {
  $im = $Files | ForEach-Object { [Drawing.Bitmap]::FromFile($_) }
  $w = [int](($im | Measure-Object Width -Maximum).Maximum * $Scale); $h = [int](($im | Measure-Object Height -Maximum).Maximum * $Scale)
  $b = New-Object Drawing.Bitmap ($w * $Columns), ($h * [math]::Ceiling($im.Count / $Columns)); $g = [Drawing.Graphics]::FromImage($b); $g.InterpolationMode = 'HighQualityBicubic'
  for ($i = 0; $i -lt $im.Count; $i++) { $g.DrawImage($im[$i], ($i % $Columns) * $w, [math]::Floor($i / $Columns) * $h, $w, $h) }
  $b.Save($Out); $g.Dispose(); $b.Dispose(); $im | ForEach-Object Dispose
}
