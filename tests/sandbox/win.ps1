# SPDX-License-Identifier: RPL-1.5
# Desktop helpers for tests/sandbox/qa.mjs (inside Windows Sandbox): real-screen capture, real OS mouse input,
# window facts. Physical pixels everywhere (the process is made DPI aware first).
#   shot <png>            -> "ok" | "blank" (one colour: the session is minimized/locked => inconclusive)
#   click <x> <y>         -> moves the real cursor and clicks (SendInput path, like a user)
#   drag <x> <y> <x2> <y2> -> presses the left button at the first point, moves to the second and lets go
#   fg                    -> "<process>|<title>" of the foreground window
#   win <process>         -> "x y w h" of that process's visible main window, client origin "cx cy", or "none"
#   size <process> <w> <h> -> that window at the top left of the screen, in this size
#   front <process>       -> brings that process's main window to the front
#   wins <process>        -> every visible, not minimized window of the process: "x y w h cx cy; ..."
#   list <process>        -> every visible top-level window of the process (class|title|rect)
#   tray <item> [<item2>] [<n>] -> right-clicks GDM's tray icon (UI Automation) and clicks the menu item (n: its place
#                            from the bottom, for the keyboard): "ok" | "keys" | what failed
#   screen                -> primary monitor size "w h"
#   area                  -> work area of the primary monitor "x y w h"
param([string]$cmd, [string]$a1, [string]$a2, [string]$a3, [string]$a4)
Add-Type -ReferencedAssemblies System.Drawing, System.Windows.Forms -TypeDefinition @"
using System; using System.Runtime.InteropServices; using System.Drawing; using System.Text;
public static class W {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int c, uint f);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int n);
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, IntPtr e);
  [DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct R { public int l, t, r, b; }
  [StructLayout(LayoutKind.Sequential)] public struct P { public int x, y; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out R r, int n);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref P p);
  [DllImport("user32.dll")] public static extern bool SystemParametersInfo(uint a, uint b, out R r, uint c);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  // the process's real top-level window: visible, titled, the biggest one (Process.MainWindowHandle is unreliable
  // for multi-process apps like Chromium and for GDM's hidden tray window)
  public static System.Collections.Generic.List<IntPtr> All(string name, bool iconicToo) {
    var o = new System.Collections.Generic.List<IntPtr>();
    EnumWindows((h, l) => {
      if (!IsWindowVisible(h) || (!iconicToo && IsIconic(h))) return true;
      var t = new StringBuilder(256); if (GetWindowText(h, t, 256) == 0) return true;
      int pid; GetWindowThreadProcessId(h, out pid);
      string pn; try { pn = System.Diagnostics.Process.GetProcessById(pid).ProcessName; } catch { return true; }
      if (!string.Equals(pn, name, StringComparison.OrdinalIgnoreCase)) return true;
      R r; GetWindowRect(h, out r);
      // helper windows (single-instance "-siw", tao's event target) are 18x18 and draw nothing: not a window
      // (a minimized window reports the size of its old title bar, 160x28: it counts)
      if (!IsIconic(h) && ((r.r - r.l) < 100 || (r.b - r.t) < 100)) return true;
      o.Add(h);
      return true;
    }, IntPtr.Zero);
    return o;
  }
  public static IntPtr Top(string name, bool iconicToo) {
    IntPtr best = IntPtr.Zero; long area = -1;
    foreach (var h in All(name, iconicToo)) { R r; GetWindowRect(h, out r); long a = (long)(r.r - r.l) * (r.b - r.t); if (a > area) { area = a; best = h; } }
    return best;
  }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  // taskbar > Close window, on every app window of the process (minimized ones too)
  public static int CloseAll(string name) {
    int n = 0;
    EnumWindows((h, l) => {
      if (!IsWindowVisible(h)) return true;
      var c = new StringBuilder(256); GetClassName(h, c, 256); if (c.ToString() != "Tauri Window") return true;
      int pid; GetWindowThreadProcessId(h, out pid);
      try { if (!string.Equals(System.Diagnostics.Process.GetProcessById(pid).ProcessName, name, StringComparison.OrdinalIgnoreCase)) return true; } catch { return true; }
      PostMessage(h, 0x112, (IntPtr)0xF060, IntPtr.Zero); n++;
      return true;
    }, IntPtr.Zero);
    return n;
  }
  // every visible top-level window of the process: "class|title|x,y wxh"
  public static string List(string name) {
    var o = new StringBuilder();
    EnumWindows((h, l) => {
      if (!IsWindowVisible(h)) return true;
      int pid; GetWindowThreadProcessId(h, out pid);
      string pn; try { pn = System.Diagnostics.Process.GetProcessById(pid).ProcessName; } catch { return true; }
      if (!string.Equals(pn, name, StringComparison.OrdinalIgnoreCase)) return true;
      var t = new StringBuilder(256); GetWindowText(h, t, 256); var c = new StringBuilder(256); GetClassName(h, c, 256);
      R r; GetWindowRect(h, out r);
      o.Append(c + "|" + t + "|" + r.l + "," + r.t + " " + (r.r - r.l) + "x" + (r.b - r.t) + (IsIconic(h) ? " min" : "") + "; ");
      return true;
    }, IntPtr.Zero);
    return o.ToString();
  }
}
"@
[W]::SetProcessDPIAware() | Out-Null
# the visible frame (DWM extended frame bounds: GetWindowRect also counts the invisible resize borders), then the
# client origin
function Rect($h) {
  $r = New-Object W+R
  if ([W]::DwmGetWindowAttribute($h, 9, [ref]$r, 16) -ne 0) { [W]::GetWindowRect($h, [ref]$r) | Out-Null }
  $c = New-Object W+P; [W]::ClientToScreen($h, [ref]$c) | Out-Null
  "$($r.l) $($r.t) $($r.r - $r.l) $($r.b - $r.t) $($c.x) $($c.y)"
}
function Press($e, [bool]$right) {
  $r = $e.Current.BoundingRectangle
  [W]::SetCursorPos([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2)) | Out-Null; Start-Sleep -Milliseconds 150
  $d, $u = if ($right) { 8, 16 } else { 2, 4 }
  [W]::mouse_event($d, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 60; [W]::mouse_event($u, 0, 0, 0, [IntPtr]::Zero)
}
switch ($cmd) {
  "shot" {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $first = $bmp.GetPixel(0, 0); $same = $true
    for ($i = 1; $i -lt 400 -and $same; $i++) { $p = $bmp.GetPixel(($i * 7919) % $b.Width, ($i * 104729) % $b.Height); if ($p -ne $first) { $same = $false } }
    $bmp.Save($a1, [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $bmp.Dispose()
    if ($same) { "blank" } else { "ok" }
  }
  "click" {
    # the host's own mouse, moved over the Sandbox window, takes the pointer away: wait until it stays (2 s at most)
    $moved = 0
    do {
      [W]::SetCursorPos([int]$a1, [int]$a2) | Out-Null; Start-Sleep -Milliseconds 120
      $p = [System.Windows.Forms.Cursor]::Position
      $there = [math]::Abs($p.X - [int]$a1) -le 2 -and [math]::Abs($p.Y - [int]$a2) -le 2
      if (-not $there) { $moved++ }
    } until ($there -or $moved -ge 16)
    [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 60; [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
    if ($moved) { "moved $moved" } else { "ok" }
  }
  "drag" {
    $x, $y, $x2, $y2 = [int]$a1, [int]$a2, [int]$a3, [int]$a4
    [W]::SetCursorPos($x, $y) | Out-Null; Start-Sleep -Milliseconds 200
    [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 200
    # slowly at first: the page decides that it is a drag, then Windows' own drag loop takes over
    foreach ($i in 1..30) { [W]::SetCursorPos([int]($x + ($x2 - $x) * $i / 30), [int]($y + ($y2 - $y) * $i / 30)) | Out-Null; [W]::mouse_event(1, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 60 }
    Start-Sleep -Milliseconds 600
    [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero); "ok"
  }
  "fg" {
    $h = [W]::GetForegroundWindow(); $id = 0; [W]::GetWindowThreadProcessId($h, [ref]$id) | Out-Null
    $s = New-Object System.Text.StringBuilder 512; [W]::GetWindowText($h, $s, 512) | Out-Null
    (Get-Process -Id $id -ErrorAction SilentlyContinue).ProcessName + "|" + $s.ToString()
  }
  "win" {
    $h = [W]::Top($a1, $false)
    if ($h -eq [IntPtr]::Zero) { "none"; break }
    Rect $h
  }
  "wins" { ([W]::All($a1, $false) | ForEach-Object { Rect $_ }) -join "; " }
  "front" {
    # what a user does before clicking in the browser while GDM's window is over it: GDM goes down (minimized:
    # a capture must bring it back by itself), the browser comes up maximized. Moving the foreground from another
    # process is not always allowed by Windows; minimizing is.
    $g = [W]::Top("gdm", $false)
    if ($g -ne [IntPtr]::Zero -and $a1 -ne "gdm") { [W]::ShowWindow($g, 6) | Out-Null }
    $h = [W]::Top($a1, $true)
    if ($h -eq [IntPtr]::Zero) { "none"; break }
    [W]::keybd_event(0x12, 0, 0, [IntPtr]::Zero); [W]::keybd_event(0x12, 0, 2, [IntPtr]::Zero)
    [W]::ShowWindow($h, $(if ($a1 -eq "gdm") { 9 } else { 3 })) | Out-Null
    [W]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 400
    "ok"
  }
  "size" {
    # the window at the top left of the screen, w x h: leaves some desktop free beside it
    $h = [W]::Top($a1, $false); if ($h -eq [IntPtr]::Zero) { "none"; break }
    [W]::SetWindowPos($h, [IntPtr]::Zero, 0, 0, [int]$a2, [int]$a3, 4) | Out-Null; Start-Sleep -Milliseconds 500; Rect $h
  }
  "list" { [W]::List($a1) }
  "close" { [W]::CloseAll($a1) }
  "tray" {
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
    $AE = [System.Windows.Automation.AutomationElement]
    $kids = [System.Windows.Automation.TreeScope]::Children
    $byClass = { param($c) New-Object System.Windows.Automation.PropertyCondition($AE::ClassNameProperty, $c) }
    $hit = { param($root, $pat) if ($root) { $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -like $pat } | Select-Object -First 1 } }
    # the icon by the clock, not the taskbar button of an open window (its right-click opens the jump list)
    $gdm = { param($root) if ($root) { $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -like "*Galaxy Download Manager*" -and $_.Current.ClassName -notlike "Taskbar.*" } | Select-Object -First 1 } }
    $bar = $AE::RootElement.FindFirst($kids, (& $byClass "Shell_TrayWnd"))
    $icon = & $gdm $bar
    if (-not $icon) {
      # hidden icons: open the overflow first (Windows 11 XAML flyout, Windows 10 classic window)
      $more = & $hit $bar "Show hidden icons*"
      if ($more) { Press $more $false; Start-Sleep -Milliseconds 900 }
      foreach ($c in "TopLevelWindowForOverflowXamlIsland", "NotifyIconOverflowWindow") { if (-not $icon) { $icon = & $gdm $AE::RootElement.FindFirst($kids, (& $byClass $c)) } }
    }
    # the hidden icons were open already: that press closed them
    if (-not $icon -and $a4 -ne "again") { Start-Sleep -Milliseconds 800; & $PSCommandPath tray $a1 $a2 $a3 again; break }
    if (-not $icon) { "no tray icon"; break }
    Press $icon $true; Start-Sleep -Milliseconds 700
    $item = $null
    foreach ($m in $AE::RootElement.FindAll($kids, (& $byClass "#32768"))) { foreach ($n in $a1, $a2) { if (-not $item -and $n) { $item = & $hit $m $n } } }
    # UI Automation does not always see the menu: the keyboard does (Up from nothing = the last item, Exit)
    if (-not $item) { [System.Windows.Forms.SendKeys]::SendWait("{UP $(if ($a3) { $a3 } else { 1 })}"); Start-Sleep -Milliseconds 200; [System.Windows.Forms.SendKeys]::SendWait("{ENTER}"); "keys"; break }
    Press $item $false
    "ok"
  }
  "screen" {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    "$($b.Width) $($b.Height)"
  }
  "area" {
    $r = New-Object W+R; [W]::SystemParametersInfo(0x30, 0, [ref]$r, 0) | Out-Null
    "$($r.l) $($r.t) $($r.r - $r.l) $($r.b - $r.t)"
  }
}
