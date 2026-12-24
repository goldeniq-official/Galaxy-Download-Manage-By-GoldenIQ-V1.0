# SPDX-License-Identifier: RPL-1.5
# Inside Windows Sandbox (the .wsb LogonCommand written by start.ps1): run qa.mjs with the host's Node and
# Playwright's Chromium (both mapped read-only), keep the console output, then delete what the run downloaded
# and shut the Sandbox down: its disk lives on the host's C: while it runs and is discarded when it closes.
$out = "C:\sbx\out"
$env:GDM_QA_CHROME = (Get-Item "C:\sbx\pw\chromium-*\chrome-win64\chrome.exe" | Sort-Object LastWriteTime)[-1].FullName # the newest one Playwright installed
if (Test-Path "C:\sbx\browser") {
  $env:GDM_QA_CHROME = (Get-Item "C:\sbx\browser\chrome.exe", "C:\sbx\browser\msedge.exe" -ErrorAction SilentlyContinue)[0].FullName
  $env:GDM_QA_BRANDED = "1"
}
# the Sandbox keeps its own registry but takes WebView2's files from the host: after an update there, the version it
# names does not exist, and no WebView2 window opens (GDM Setup falls back to the classic wizard). Name the real one.
$wv = "${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application"
$ver = Get-ChildItem $wv -Directory -ErrorAction SilentlyContinue | Where-Object Name -match '^\d+(\.\d+){3}$' | Sort-Object { [version]$_.Name } | Select-Object -Last 1
$eu = "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate"; $id = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
if ($ver -and (Test-Path "$eu\ClientState\$id") -and -not (Test-Path (Get-ItemProperty "$eu\ClientState\$id").EBWebView)) {
  Set-ItemProperty "$eu\Clients\$id" pv $ver.Name
  Set-ItemProperty "$eu\ClientState\$id" pv $ver.Name
  Set-ItemProperty "$eu\ClientState\$id" EBWebView $ver.FullName # the one WebView2's loader opens
}
# the test web server listens on the LAN address too (network-drop test): allow Node up front, or Windows
# Firewall's prompt covers the window the next real click aims at
netsh advfirewall firewall add rule name="gdm-qa node" dir=in action=allow program="C:\sbx\node\node.exe" enable=yes | Out-Null
& "C:\sbx\node\node.exe" "C:\sbx\in\qa\qa.mjs" *>&1 | Out-File -FilePath "$out\console.txt" -Encoding utf8
$code = $LASTEXITCODE
Get-ChildItem "$env:USERPROFILE\Downloads" -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
Get-ChildItem $env:TEMP -Filter "gdm-qa-*" -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
Set-Content -Path "$out\done.txt" -Value "done $code"
shutdown.exe /s /t 10
