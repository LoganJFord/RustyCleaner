# Starts a separate, throw-away copy of rustyfiles that lists RustyCleaner in Settings > Add-ons, so the add-on can be
# tried (Install, Open, Remove) before it is in rustyfiles' own list. Your real rustyfiles settings are not touched.
#   .\scripts\try-in-rustyfiles.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$exe = @("$env:LOCALAPPDATA\rustyfiles\rustyfiles.exe", "$env:ProgramFiles\rustyfiles\rustyfiles.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $exe) { $exe = (Get-Command rustyfiles.exe -ErrorAction SilentlyContinue).Source }
if (-not $exe) { throw "rustyfiles.exe was not found. Install rustyfiles first, or edit this script with its path." }
$config = Join-Path $env:TEMP 'rustycleaner-try-rustyfiles'
New-Item -ItemType Directory -Force $config | Out-Null
$env:RUSTYFILES_ADDONS_MANIFEST = Join-Path $root 'addons.local.json'
$env:RUSTYFILES_CONFIG_DIR = $config
$env:RUSTYFILES_MULTI_INSTANCE = '1'
Write-Host "Starting $exe with the add-on list $($env:RUSTYFILES_ADDONS_MANIFEST)"
Write-Host "Open Settings > Add-ons: RustyCleaner should be listed. Install it, then Open it."
Start-Process $exe -ArgumentList '--settings=addons'
