# This fixed script is invoked only on an explicit exit request. No polling.
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$source = [Console]::ReadLine()
$number = [uint32][Console]::ReadLine()
$path = [IO.Path]::GetFullPath([Console]::ReadLine())
$expected = [Console]::ReadLine()
$session = [Diagnostics.Process]::GetCurrentProcess().SessionId
$comparison = [StringComparison]::OrdinalIgnoreCase
if ($source -eq 'local') {
    $candidates = [Diagnostics.Process]::GetProcessById($number)
} elseif ($source -eq 'steam') {
    $path = $path.TrimEnd('\') + '\'
    $candidates = [Diagnostics.Process]::GetProcesses()
} else { exit 10 }

$found = $null
foreach ($candidate in $candidates) {
    try {
        if ($candidate.SessionId -ne $session -or $candidate.MainWindowHandle -eq [IntPtr]::Zero) { continue }
        $exe = $candidate.MainModule.FileName
        if ($source -eq 'local') {
            if (![string]::Equals($exe, $path, $comparison)) { continue }
        } elseif (!$exe.StartsWith($path, $comparison)) { continue }
        $name = [IO.Path]::GetFileName($exe)
        if ($name -in 'Steam.exe','steamwebhelper.exe','GameOverlayUI.exe','RustSteam.exe') { continue }
        if ($found) { exit 11 }
        $found = $candidate
        $filename = $name
    } catch { continue }
}
if (!$found) { exit 10 }

# Tie the confirmation to this exact process lifetime and main window. A game
# that has restarted or switched to a different window needs new consent.
$identity = '{0}:{1}:{2}' -f $found.Id, $found.StartTime.ToUniversalTime().Ticks, $found.MainWindowHandle.ToInt64()
if (!$expected) {
    [Console]::WriteLine($identity)
    [Console]::WriteLine($filename)
    exit 0
}
if ($expected -cne $identity -or $found.HasExited) { exit 12 }
if ($source -eq 'steam') {
    $running = Get-ItemPropertyValue -LiteralPath 'HKCU:\Software\Valve\Steam' -Name RunningAppID
    if ($number -ne $running) { exit 12 }
}
if (!$found.CloseMainWindow()) { exit 13 }
exit 0
