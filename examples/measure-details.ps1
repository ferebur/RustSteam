param(
    [ValidateSet('debug','release','installed')][string]$Build='release',
    [ValidateRange(1,30)][int]$Seconds=5,
    [switch]$Gpu
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$base=Join-Path $root ('target\details-bench-'+[guid]::NewGuid().ToString('N'))
$steam=Join-Path $base 'Steam'
$roaming=Join-Path $base 'roaming'
$local=Join-Path $base 'local'
$temp=Join-Path $base 'temp'
$apps=Join-Path $steam 'steamapps'; $cfg=Join-Path $roaming 'RustSteam'
$art=Join-Path $steam 'appcache\librarycache'
$null=New-Item -ItemType Directory -Force -Path $apps,$cfg,$local,$temp,$art
Set-Content -LiteralPath (Join-Path $cfg 'settings.ini') -Encoding ascii -Value ("steam_path="+$steam)
Set-Content -LiteralPath (Join-Path $apps 'libraryfolders.vdf') -Encoding ascii -Value '"libraryfolders" {}'
$profile=@((@('RustSteam/1',0,0,0,0,'true','true') -join [char]9),'favorites','hidden')
for($i=0;$i -lt 6;$i++){ $profile+=(@('collection',"Collection $i",1001) -join [char]9) }
$profile+='end'
Set-Content -LiteralPath (Join-Path $cfg 'profile.txt') -Encoding utf8NoBOM -Value $profile
Add-Type -AssemblyName System.Drawing
function MakeArtwork($path,$w,$h) {
 $img=[System.Drawing.Bitmap]::new($w,$h)
 try {
  $g=[System.Drawing.Graphics]::FromImage($img)
  try {
   $g.Clear([System.Drawing.Color]::FromArgb(20,35,60))
   for($k=0;$k -lt 48;$k++){
    $brush=[System.Drawing.SolidBrush]::new([System.Drawing.Color]::FromArgb(($k*37)%255,($k*77)%255,($k*113)%255))
    try {$g.FillRectangle($brush,($k*157)%$w,($k*61)%$h,[int]($w/5),[int]($h/3))} finally {$brush.Dispose()}
   }
  } finally {$g.Dispose()}
  $img.Save($path,[System.Drawing.Imaging.ImageFormat]::Jpeg)
 } finally {$img.Dispose()}
}
MakeArtwork (Join-Path $base 'sample-header.jpg') 460 215
MakeArtwork (Join-Path $base 'sample-hero.jpg') 1920 620
foreach($id in 1001..1021){
 $acf='"AppState" { "appid" "{0}" "name" "Offline Game {0}" "installdir" "Game{0}" "StateFlags" "4" "LastPlayed" "{0}" }'.Replace('{0}',[string]$id)
 Set-Content -LiteralPath (Join-Path $apps "appmanifest_$id.acf") -Encoding ascii -Value $acf
 Copy-Item -LiteralPath (Join-Path $base 'sample-header.jpg') -Destination (Join-Path $art ($id.ToString()+'_header.jpg'))
 Copy-Item -LiteralPath (Join-Path $base 'sample-hero.jpg') -Destination (Join-Path $art ($id.ToString()+'_library_hero.jpg'))
}
$native=@"
using System;
using System.Runtime.InteropServices;
public static class RustSteamDetailsBench {
 [StructLayout(LayoutKind.Sequential)] public struct Point { public int x,y; }
 [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
 [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd,out Rect rect);
 [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hwnd,ref Point point);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint msg,UIntPtr wp,IntPtr lp);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
 public static IntPtr Pack(int x,int y) { return (IntPtr)((x & 0xffff)|((y & 0xffff)<<16)); }
 public static void Move(IntPtr h,int x,int y) { if(!PostMessage(h,0x200,UIntPtr.Zero,Pack(x,y)))throw new Exception("Mouse post failed"); }
 public static void Wheel(IntPtr h,int x,int y,int delta) { Point p=new Point{x=x,y=y}; ClientToScreen(h,ref p); if(!PostMessage(h,0x20a,(UIntPtr)(uint)((delta&0xffff)<<16),Pack(p.x,p.y)))throw new Exception("Wheel post failed"); }
}
"@
Add-Type -TypeDefinition $native
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$exe=if($Build -eq 'installed'){ (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path ([Environment]::GetFolderPath('Programs')) 'RustSteam.lnk')).TargetPath } else {Join-Path $root "target\$Build\ruststeam.exe"}
$psi=[Diagnostics.ProcessStartInfo]::new($exe); $psi.UseShellExecute=$false; $psi.WorkingDirectory=$base; $psi.WindowStyle=[Diagnostics.ProcessWindowStyle]::Hidden
$psi.Environment['APPDATA']=$roaming; $psi.Environment['LOCALAPPDATA']=$local; $psi.Environment['TMP']=$temp; $psi.Environment['TEMP']=$temp
$psi.Environment.Remove('SLINT_BACKEND')|Out-Null
if($Gpu){$psi.ArgumentList.Add('--gpu')}
$p=[Diagnostics.Process]::Start($psi)
Write-Host "Test PID $($p.Id), $Build, GPU=$Gpu"
try {
 $null=$p.WaitForInputIdle(10000); $t=[Diagnostics.Stopwatch]::StartNew()
 do{Start-Sleep -Milliseconds 100;$p.Refresh()}while(!$p.HasExited -and $p.MainWindowHandle -eq 0 -and $t.ElapsedMilliseconds -lt 6000)
 if($p.HasExited -or !$p.MainWindowHandle) {throw 'No test window'}
 $h=$p.MainWindowHandle
 $rect=[RustSteamDetailsBench+Rect]::new(); $null=[RustSteamDetailsBench]::GetClientRect($h,[ref]$rect)
 "visible=$([RustSteamDetailsBench]::IsWindowVisible($h)), client=$($rect.right)x$($rect.bottom)"
 $ae=[System.Windows.Automation.AutomationElement]
 $scope=[System.Windows.Automation.TreeScope]::Descendants
 $win=$ae::FromHandle($h)
 if($win.Current.ProcessId -ne $p.Id) {throw 'Unexpected window'}
 function FindButton($name) { $win.FindFirst($scope,[System.Windows.Automation.PropertyCondition]::new($ae::NameProperty,$name)) }
 function WaitButton($name) {
  $until=[DateTime]::UtcNow.AddSeconds(6)
  do { $item=FindButton $name;if($item -and $item.Current.IsEnabled){return $item};Start-Sleep -Milliseconds 100 } while([DateTime]::UtcNow -lt $until)
  throw "Missing enabled button: $name"
 }
 function InvokeButton($name) { (WaitButton $name).GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() }
 function XY($x,$y){ @([int]($x*$rect.right/1220),[int]($y*$rect.bottom/790)) }
 function MeasurePhase($name,$kind,$isOpen){
  Start-Sleep -Milliseconds 500
  $p.Refresh(); $start=$p.TotalProcessorTime.TotalMilliseconds
  $clock=[Diagnostics.Stopwatch]::StartNew();$count=0
  while($clock.Elapsed.TotalSeconds -lt $Seconds){
   if($kind -eq 'hover') {
    $a=if($isOpen) { @(@(450,305),@(530,305),@(590,305),@(650,305),@(700,305),@(700,330)) } else { @(@(350,400),@(540,400),@(730,400),@(900,400),@(1000,400),@(1000,440)) }
    $xy=XY $a[$count%$a.Count][0] $a[$count%$a.Count][1]
    [RustSteamDetailsBench]::Move($h,$xy[0],$xy[1])
   } elseif($kind -eq 'wheel') {
    $xy=if($isOpen){XY 880 620}else{XY 890 610}
    $delta=if(($count%12) -lt 6){-120}else{120}
    [RustSteamDetailsBench]::Wheel($h,$xy[0],$xy[1],$delta)
   }
   $count++
   Start-Sleep -Milliseconds 16
  }
  $p.Refresh(); $cpu=$p.TotalProcessorTime.TotalMilliseconds-$start
  $elapsed=$clock.Elapsed.TotalMilliseconds
  '{0,-18} cpu_ms={1:F0} wall_ms={2:F0} one_core_pct={3:F1} private_mib={4:F1} messages={5} responding={6}' -f $name,$cpu,$elapsed,(100*$cpu/$elapsed),($p.PrivateMemorySize64/1MB),$(if($kind -eq 'idle'){0}else{$count}),$p.Responding
 }
 $dice=WaitButton 'Случайная игра'
 Start-Sleep -Seconds 2
 MeasurePhase 'closed-idle' 'idle' $false
 MeasurePhase 'closed-hover' 'hover' $false
 MeasurePhase 'closed-scroll' 'wheel' $false
 InvokeButton 'Случайная игра'
 $null=WaitButton 'Закрыть карточку'
 Start-Sleep -Seconds 2
 MeasurePhase 'open-idle' 'idle' $true
 MeasurePhase 'open-hover' 'hover' $true
 MeasurePhase 'open-scroll' 'wheel' $true
 InvokeButton 'Закрыть карточку'
 MeasurePhase 'closed-again' 'idle' $false
 $null=$p.CloseMainWindow(); if(!$p.WaitForExit(5000)){throw 'Did not close'}; "exit=$($p.ExitCode)"
 if($p.ExitCode -ne 0){throw 'Unexpected exit'}
} finally {
 if(!$p.HasExited){$p.Kill()}
 $p.Dispose()
}