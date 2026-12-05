# disp.ps1 list | set W H HZ  — modes de l'écran HDMI (premier écran non principal)
param([string]$op = 'list', [int]$w = 0, [int]$h = 0, [int]$hz = 0)
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Collections.Generic;
public class DX {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Ansi)]
  public struct DEVMODE { [MarshalAs(UnmanagedType.ByValTStr, SizeConst=32)] public string dmDeviceName; public short dmSpecVersion, dmDriverVersion, dmSize, dmDriverExtra; public int dmFields, dmPositionX, dmPositionY, dmDisplayOrientation, dmDisplayFixedOutput; public short dmColor, dmDuplex, dmYResolution, dmTTOption, dmCollate; [MarshalAs(UnmanagedType.ByValTStr, SizeConst=32)] public string dmFormName; public short dmLogPixels; public int dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency, dmICMMethod, dmICMIntent, dmMediaType, dmDitherType, dmReserved1, dmReserved2, dmPanningWidth, dmPanningHeight; }
  [DllImport("user32.dll", CharSet=CharSet.Ansi)] public static extern bool EnumDisplaySettings(string dev, int mode, ref DEVMODE dm);
  [DllImport("user32.dll", CharSet=CharSet.Ansi)] public static extern int ChangeDisplaySettingsEx(string dev, ref DEVMODE dm, IntPtr hwnd, int flags, IntPtr param);
  public static string List(string dev) { var s = new SortedSet<string>(); var dm = new DEVMODE(); dm.dmSize=(short)Marshal.SizeOf(dm); for (int i=0; EnumDisplaySettings(dev, i, ref dm); i++) s.Add(dm.dmPelsWidth+"x"+dm.dmPelsHeight+"@"+dm.dmDisplayFrequency); EnumDisplaySettings(dev, -1, ref dm); return "actuel: "+dm.dmPelsWidth+"x"+dm.dmPelsHeight+"@"+dm.dmDisplayFrequency+" pos "+dm.dmPositionX+","+dm.dmPositionY+"\n"+string.Join(" ", s); }
  public static int Set(string dev, int w, int h, int hz) { var dm = new DEVMODE(); dm.dmSize=(short)Marshal.SizeOf(dm); EnumDisplaySettings(dev, -1, ref dm); dm.dmPelsWidth=w; dm.dmPelsHeight=h; dm.dmDisplayFrequency=hz; dm.dmFields = 0x80000 | 0x100000 | 0x400000; return ChangeDisplaySettingsEx(dev, ref dm, IntPtr.Zero, 1, IntPtr.Zero); }
}
"@
$s = [System.Windows.Forms.Screen]::AllScreens | Where-Object { -not $_.Primary } | Select-Object -First 1
if (-not $s) { 'aucun écran secondaire'; exit 1 }
$dev = $s.DeviceName
if ($op -eq 'set') { "ChangeDisplaySettingsEx $dev ${w}x${h}@${hz} -> " + [DX]::Set($dev, $w, $h, $hz) + " (0 = ok)"; Start-Sleep 2 }
"$dev " + [DX]::List($dev)
