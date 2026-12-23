param([string]$New, [string]$Old, [string]$Out)
$ErrorActionPreference = "Continue"
New-Item -ItemType Directory -Force $Out | Out-Null
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
Add-Type @'
using System;using System.Text;using System.Collections.Generic;using System.Runtime.InteropServices;
public class W{
[StructLayout(LayoutKind.Sequential)]public struct N{public uint cb;public IntPtr h;public uint id;public Guid g;}
[DllImport("shell32.dll")]static extern int Shell_NotifyIconGetRect(ref N n,out R r);
public static int[] Icon(){N n=new N();n.cb=(uint)Marshal.SizeOf(typeof(N));n.h=FindWindow("ExiaConnectTray",null);n.id=1;R r;int e=Shell_NotifyIconGetRect(ref n,out r);return new[]{e,r.l,r.t,r.r,r.b};}
[StructLayout(LayoutKind.Sequential)]public struct R{public int l,t,r,b;}
public delegate bool P(IntPtr h,IntPtr l);
[DllImport("user32.dll")]static extern bool EnumWindows(P p,IntPtr l);
[DllImport("user32.dll")]static extern uint GetWindowThreadProcessId(IntPtr h,out uint p);
[DllImport("user32.dll")]static extern bool GetWindowRect(IntPtr h,out R r);
[DllImport("user32.dll")]static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern int GetClassName(IntPtr h,StringBuilder s,int n);
[DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern int GetWindowText(IntPtr h,StringBuilder s,int n);
[DllImport("user32.dll")]static extern IntPtr GetWindowLongPtr(IntPtr h,int i);
[DllImport("user32.dll",CharSet=CharSet.Unicode)]public static extern IntPtr FindWindow(string c,string t);
[DllImport("user32.dll")]public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
[DllImport("user32.dll")]public static extern IntPtr GetForegroundWindow();
[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);
[DllImport("user32.dll")]static extern void mouse_event(uint f,int x,int y,uint d,UIntPtr e);
[DllImport("user32.dll")]public static extern bool SetProcessDPIAware();
public static void Click(int x,int y,bool right){SetCursorPos(x,y);System.Threading.Thread.Sleep(80);mouse_event(right?8u:2u,0,0,0,UIntPtr.Zero);System.Threading.Thread.Sleep(40);mouse_event(right?16u:4u,0,0,0,UIntPtr.Zero);}
public static void Drag(int x,int y,int dx,int dy){SetCursorPos(x,y);System.Threading.Thread.Sleep(80);mouse_event(2u,0,0,0,UIntPtr.Zero);for(int i=1;i<=10;i++){System.Threading.Thread.Sleep(20);SetCursorPos(x+dx*i/10,y+dy*i/10);}mouse_event(4u,0,0,0,UIntPtr.Zero);}
public static string List(uint pid){var o=new StringBuilder();EnumWindows((h,l)=>{uint p;GetWindowThreadProcessId(h,out p);if(p==pid&&IsWindowVisible(h)){R r;GetWindowRect(h,out r);var c=new StringBuilder(99);GetClassName(h,c,99);var t=new StringBuilder(99);GetWindowText(h,t,99);o.AppendFormat("[{0} '{1}' {2},{3} {4}x{5} style {6:x} ex {7:x} front={8}]",c,t,r.l,r.t,r.r-r.l,r.b-r.t,(long)GetWindowLongPtr(h,-16),(long)GetWindowLongPtr(h,-20),GetForegroundWindow()==h);}return true;},IntPtr.Zero);return o.Length==0?"none":o.ToString();}
public static int[] Panel(uint pid){int[] v=null;EnumWindows((h,l)=>{uint p;GetWindowThreadProcessId(h,out p);R r;if(p==pid&&IsWindowVisible(h)){GetWindowRect(h,out r);if(r.r-r.l>200){v=new[]{r.l,r.t,r.r,r.b};}}return true;},IntPtr.Zero);return v;}
}
'@
[W]::SetProcessDPIAware() | Out-Null
$dir = "$env:LOCALAPPDATA\Programs\Exia Connect"; $exe = "$dir\Exia Connect.exe"
function Shot($n) { $b=[System.Windows.Forms.SystemInformation]::VirtualScreen; $i=New-Object System.Drawing.Bitmap $b.Width,$b.Height; $g=[System.Drawing.Graphics]::FromImage($i); try { $g.CopyFromScreen($b.X,$b.Y,0,0,$i.Size) } catch { "shot failed: $_" }; $i.Save("$Out\$n.png"); $g.Dispose(); $i.Dispose() }
function Mem($id,$l) { $p=Get-Process -Id $id -ErrorAction SilentlyContinue; if(!$p){"$l GONE";return}; $w=(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$id").WorkingSetPrivate; "{0}: private WS {1:n1} MB, commit {2:n1} MB, WS {3:n1} MB" -f $l,($w/1MB),($p.PrivateMemorySize64/1MB),($p.WorkingSet64/1MB) }
function Tray([int64]$l) { $h=[W]::FindWindow("ExiaConnectTray",[NullString]::Value); [W]::PostMessage($h,0x8375,[IntPtr]1,[IntPtr]$l) | Out-Null }
$k="HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"; "transparency was $((Get-ItemProperty $k -EA SilentlyContinue).EnableTransparency)"; New-Item $k -Force -EA SilentlyContinue | Out-Null; Set-ItemProperty $k EnableTransparency 1 -Type DWord; Get-CimInstance Win32_VideoController | % { "gpu $($_.Name)" }
"screen $([System.Windows.Forms.SystemInformation]::VirtualScreen) explorer $((Get-Process explorer -EA SilentlyContinue).Count) session $((Get-Process -Id $PID).SessionId)"
"os $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version)  tray $([W]::FindWindow('Shell_TrayWnd',[NullString]::Value))"


Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$run="HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"; $ok="HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
function Key { $v=(Get-ItemProperty $run -EA SilentlyContinue)."Exia Connect"; if($v){$v}else{"none"} }
function State($n) { $l=Get-Content "$HOME\.exia-connect-login" -EA SilentlyContinue; $w=Get-Content "$HOME\.exia-connect-wifi" -EA SilentlyContinue; "== ${n}: run=[$(Key)] login=[$l] wifi=[$w]" }
function App { Get-Process "Exia Connect" -EA SilentlyContinue | select -First 1 }
function Kids { $a=App; if(!$a){return @()}; $c=New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ProcessIdProperty,$a.Id); $t=[System.Windows.Automation.AutomationElement]::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children,$c); foreach($w in $t){ $w.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) } }
function Names { (Kids | % { "$($_.Current.ControlType.ProgrammaticName -replace 'ControlType.','')='$($_.Current.Name)'@$([int]$_.Current.BoundingRectangle.X),$([int]$_.Current.BoundingRectangle.Y)" }) -join " | " }
function Press($name) { foreach($i in 1..6){ $e=Kids | ? { $_.Current.Name -eq $name } | select -First 1; if($e){break}; Start-Sleep 1 }; if(!$e){"no element '$name'";return}; $r=$e.Current.BoundingRectangle; $x=[int]($r.X+$r.Width/2); $y=[int]($r.Y+$r.Height/2); [W]::Click($x,$y,$false); Start-Sleep 2; "pressed '$name' at $x,$y" }
function Toggle($name) { $e=Kids | ? { $_.Current.Name -eq $name } | select -First 1; if(!$e){"no '$name'";return}; try { "'$name' is $($e.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Current.ToggleState)" } catch { "'$name' has no toggle pattern: $($_.Exception.Message)" } }
function Quit { $h=[W]::FindWindow("ExiaConnectTray",[NullString]::Value); Get-Process "Exia Connect" -EA SilentlyContinue | Stop-Process -Force; Start-Sleep 2 }
function Open { Start-Process $exe | Out-Null; Start-Sleep 6 }
State "0 clean machine"
$s=Start-Process $New -PassThru; Start-Sleep 6; $q=[W]::Panel($s.Id); Shot "1-installer"
[W]::Click(($q[0]+$q[2])/2,$q[3]-32,$false); Start-Sleep 10; Shot "2-installed"
State "1 installed and opened"; $a=App; "windows: $([W]::List($a.Id))"; Names
if (!(Names).Contains('Settings')) { $p=[W]::Panel($a.Id); [W]::Click($p[2]-34,$p[1]+34,$false); Start-Sleep 2 } else { Press "Settings" }
Shot "3-settings"; Names
Toggle "Open at Login"; Toggle "Renew over Wi-Fi"
Press "Open at Login"; State "2 login off"; Toggle "Open at Login"; Shot "4-login-off"
Press "Open at Login"; State "3 login on again"; Toggle "Open at Login"
Press "Renew over Wi-Fi"; Start-Sleep 2; State "4 wifi off"; Toggle "Renew over Wi-Fi"; Shot "5-wifi-off"
Press "Renew over Wi-Fi"; Start-Sleep 2; State "5 wifi on"
New-Item $ok -Force -EA SilentlyContinue | Out-Null; Set-ItemProperty $ok "Exia Connect" ([byte[]](3,0,0,0,1,2,3,4,5,6,7,8)) -Type Binary
[W]::Click(200,300,$false); Start-Sleep 2; Open; Names
if (!(Names).Contains('Open at Login')) { Press "Settings" }
State "6 turned off in Task Manager"; Toggle "Open at Login"; Shot "6-task-manager-off"
Press "Open at Login"; State "7 turned on in Connect"; Toggle "Open at Login"; "approved: $((Get-ItemProperty $ok -EA SilentlyContinue).'Exia Connect')"
Quit; "gone: $(!(App))"
$c=Key; if ($c -match '^"([^"]+)"\s*(.*)$') { Start-Process $Matches[1] $Matches[2] }; Start-Sleep 8; $a=App; "8 started from the login command: pid $($a.Id) windows $([W]::List($a.Id)) tray $([W]::FindWindow('ExiaConnectTray',[NullString]::Value))"; Mem $a.Id "8 tray"; Shot "7-login-start"
Open; Names | Out-Null; Start-Sleep 2; if (!(Names).Contains('Open at Login')) { Press "Settings" }; Toggle "Open at Login"; Press "Open at Login"; Toggle "Open at Login"; State "9 off"
Quit; Start-Process $exe "--hidden"; Start-Sleep 6; State "10 relaunched after off"
$a=App; Quit; Start-Process $New "--update $($a.Id) --hidden"; Start-Sleep 10; State "11 updated after off"; "app: $((App).Id)"; Open; Names | Out-Null; Start-Sleep 2; Press "Settings"; Toggle "Open at Login"; Shot "11-still-off"
Quit; Remove-Item "$HOME\.exia-connect*" -Force -Recurse; Remove-Item "$env:LOCALAPPDATA\Programs\*xia-connect*","$dir" -Force -Recurse; Remove-ItemProperty $run "Exia Connect" -EA SilentlyContinue
Start-Process $Old "--update 999999 --hidden"; Start-Sleep 12; State "12 on 0.2.2"; $a=App; "0.2.2 pid $($a.Id) $((Get-Item $exe).VersionInfo.FileVersion)"
Start-Process $New "--update $($a.Id) --hidden"; Start-Sleep 1; Quit; Start-Sleep 14; State "13 updated from 0.2.2"; $a=App; "new pid $($a.Id) size $((Get-Item $exe).Length) windows $([W]::List($a.Id))"
Quit; Get-WinEvent -FilterHashtable @{LogName='Application';Level=2} -MaxEvents 5 -EA SilentlyContinue | % { $_.Message.Substring(0,[Math]::Min(300,$_.Message.Length)) }
"== phone over Wi-Fi"
[IO.File]::WriteAllText("$HOME\.exia-connect-wifi", '{"on":true,"devices":[],"met":[{"id":"FAKE","name":"Test iPhone","os":"27.2","ipad":false}]}')
$m=Start-Process python -ArgumentList "$PSScriptRoot\mux.py" -RedirectStandardOutput "$Out\mux.log" -RedirectStandardError "$Out\mux.err" -PassThru -NoNewWindow; Start-Sleep 2
Start-Process $exe "--hidden"
foreach($i in 1..5){ Start-Sleep 8; "wifi=[$(Get-Content "$HOME\.exia-connect-wifi")]" }
$a=App; "alive pid $($a.Id)"; Mem $a.Id "14 phone"; Open; Names; Shot "8-phone"; Start-Sleep 12; "alive with panel open pid $((App).Id)"; Get-Content "$Out\mux.log"; Get-Content "$Out\mux.err"
Get-WinEvent -FilterHashtable @{LogName='Application';Level=2} -MaxEvents 5 -EA SilentlyContinue | % { $_.Message.Substring(0,[Math]::Min(300,$_.Message.Length)) }
