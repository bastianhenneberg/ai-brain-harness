# AI Brain Harness — installation for Windows
#
#   $env:AI_BRAIN_INSTANZ = 'https://brain.example.com'
#   irm https://raw.githubusercontent.com/bastianhenneberg/ai-brain-harness/main/install.ps1 | iex
#
# This script installs nothing itself. It fetches the install script of your
# AI Brain instance and runs it.
#
# Why the detour: without AI Brain the harness is useless, and the instance
# knows its own address, so it can write it into its script and `connect`
# needs no argument afterwards. A script from a repository does not know
# which instance you want to connect to.
#
# The instance's script brings the tray along (on Windows it uses
# Shell_NotifyIcon through the tray-icon crate instead of StatusNotifierItem).
# It ships unsigned, and the script says so.

$ErrorActionPreference = 'Stop'

# Windows PowerShell 5.1 may still negotiate TLS 1.0, depending on the system.
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Instance = $env:AI_BRAIN_INSTANZ

if (-not $Instance) {
    Write-Host 'Address of your AI Brain instance (e.g. https://brain.example.com):'
    $Instance = Read-Host '  Address'
}

$Instance = $Instance.Trim().TrimEnd('/')

if (-not $Instance) {
    Write-Host 'Cannot go on without an address.'
    exit 1
}

# Without a scheme the joined URL would be invalid: a typo that would
# otherwise come out as an unreadable connection error.
if ($Instance -notmatch '^https?://') {
    $Instance = "https://$Instance"
}

Write-Host "Fetching the install script from $Instance …"

try {
    $installer = Invoke-RestMethod -Uri "$Instance/install.ps1"
} catch {
    Write-Host ''
    Write-Host "$Instance serves no install script."
    Write-Host $_.Exception.Message
    Write-Host ''
    Write-Host 'Check the address. If an older AI Brain version runs there, it does'
    Write-Host 'not serve the harness yet; then build it from source (needs Rust'
    Write-Host 'from https://rustup.rs):'
    Write-Host ''
    Write-Host '  cargo install --git https://github.com/bastianhenneberg/ai-brain-harness'
    exit 1
}

Invoke-Expression $installer
