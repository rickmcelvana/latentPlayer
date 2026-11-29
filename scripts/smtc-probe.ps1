# Phase 4 M1's desktop check: reads -- and optionally drives -- the app's Windows media
# session through the same API the OS media flyout uses, so SMTC can be verified without
# pressing a key or clicking the flyout. Windows PowerShell 5.1 only (it projects WinRT
# types; PowerShell 7 does not). Start the app and play something first, then:
#
#   powershell -File scripts\smtc-probe.ps1                  # what Windows shows
#   powershell -File scripts\smtc-probe.ps1 -Action next     # toggle | next | previous | seek30
#
# Only this app's session is touched: `latentPlayer.exe` when installed, `app.exe` under
# `cargo tauri dev`. Anything else playing on the machine is left alone.
param([string]$Action = "", [string]$App = '^(latentPlayer|app)\.exe$')
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
  $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, [Type]$type) {
  $task = $asTask.MakeGenericMethod($type).Invoke($null, @($op))
  $task.Wait(5000) | Out-Null
  $task.Result
}
[void][Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
$manager = Await ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
foreach ($s in $manager.GetSessions()) {
  if ($s.SourceAppUserModelId -notmatch $App) { continue }
  if ($Action -eq 'toggle') { Await ($s.TryTogglePlayPauseAsync()) ([bool]) | Out-Null; Start-Sleep -Milliseconds 1500 }
  if ($Action -eq 'next') { Await ($s.TrySkipNextAsync()) ([bool]) | Out-Null; Start-Sleep -Milliseconds 2500 }
  if ($Action -eq 'previous') { Await ($s.TrySkipPreviousAsync()) ([bool]) | Out-Null; Start-Sleep -Milliseconds 2500 }
  if ($Action -eq 'seek30') { Await ($s.TryChangePlaybackPositionAsync(300000000)) ([bool]) | Out-Null; Start-Sleep -Milliseconds 1500 }
  $p = Await ($s.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
  $info = $s.GetPlaybackInfo()
  $t = $s.GetTimelineProperties()
  [pscustomobject]@{
    App = $s.SourceAppUserModelId; Title = $p.Title; Artist = $p.Artist; Album = $p.AlbumTitle
    HasThumbnail = [bool]$p.Thumbnail; Status = $info.PlaybackStatus
    Position = [math]::Round($t.Position.TotalSeconds, 1); End = [math]::Round($t.EndTime.TotalSeconds, 1)
  } | Format-List
}
