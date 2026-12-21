param(
  [switch]$KeepHelper
)

$ErrorActionPreference = "Continue"
$AppId = "link.aurelixes.desktop"
$ServiceName = "AurelixHelper"

function Test-IsAdmin {
  $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
  $principal = New-Object Security.Principal.WindowsPrincipal($identity)
  return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

Write-Host "[reset:win] Stopping running Aurelix / core processes..."
Get-Process -Name "aurelix-desktop", "aurelix-core", "mihomo" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

if (-not $KeepHelper) {
  $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
  if ($svc) {
    if (Test-IsAdmin) {
      Write-Host "[reset:win] Stopping and removing Windows service $ServiceName..."
      Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
      sc.exe delete $ServiceName | Out-Null
    } else {
      Write-Warning "[reset:win] Administrator privileges required to remove service '$ServiceName'. Re-run in an elevated PowerShell to remove it, or pass -KeepHelper."
    }
  }
  if (Test-IsAdmin) {
    foreach ($dir in @(
      (Join-Path $env:ProgramData "AurelixHelper"),
      (Join-Path $env:ProgramFiles "AurelixHelper")
    )) {
      if (Test-Path $dir) {
        Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
      }
    }
  }
} else {
  Write-Host "[reset:win] Keeping $ServiceName service (-KeepHelper)."
}

Write-Host "[reset:win] Checking and restoring Windows system proxy & TUN DNS..."
$inetKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings"
try {
  $proxyServer = (Get-ItemProperty -Path $inetKey -Name ProxyServer -ErrorAction SilentlyContinue).ProxyServer
  if ($proxyServer -and $proxyServer -like "*127.0.0.1:*") {
    Set-ItemProperty -Path $inetKey -Name ProxyEnable -Value 0 -ErrorAction SilentlyContinue
    Write-Host "[reset:win] Disabled Windows system proxy pointing to $proxyServer."
  }
} catch {}

if (Test-IsAdmin) {
  try {
    Get-DnsClientServerAddress -AddressFamily IPv4 -ErrorAction SilentlyContinue |
      Where-Object { $_.ServerAddresses -contains "198.18.0.2" } |
      ForEach-Object {
        Set-DnsClientServerAddress -InterfaceIndex $_.InterfaceIndex -ResetServerAddresses -ErrorAction SilentlyContinue
        Write-Host "[reset:win] Reset stale TUN DNS on interface index $($_.InterfaceIndex)."
      }
  } catch {}
}
ipconfig.exe /flushdns | Out-Null

Write-Host "[reset:win] Clearing Windows Credential Manager session entries..."
$credLines = cmdkey.exe /list 2>$null
foreach ($line in $credLines) {
  if ($line -match "Target:\s*(.+)$") {
    $target = $Matches[1].Trim()
    if ($target -like "*$AppId*") {
      cmdkey.exe /delete:$target | Out-Null
      Write-Host "[reset:win] Deleted credential: $target"
    }
  }
}

Write-Host "[reset:win] Removing user data, WebView2 cache, and autostart entry..."
foreach ($dir in @(
  (Join-Path $env:APPDATA $AppId),
  (Join-Path $env:LOCALAPPDATA $AppId)
)) {
  if (Test-Path $dir) {
    Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
  }
}

$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
Remove-ItemProperty -Path $runKey -Name "Aurelix" -ErrorAction SilentlyContinue

Write-Host "[reset:win] Done. Aurelix Desktop is reset to first-launch state."
