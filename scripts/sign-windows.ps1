# Signs one file for Windows. Inno Setup runs it (see packaging/windows/giteneitor.iss), once per file:
#   powershell -NoProfile -File scripts\sign-windows.ps1 <file>
# What it uses comes from the environment, so no secret is in a command line that is printed:
#   GITENEITOR_SIGN_PFX, GITENEITOR_SIGN_PFX_PASSWORD   a code signing certificate in a .pfx file
#   GITENEITOR_SIGN_DLIB, GITENEITOR_SIGN_METADATA      Azure Artifact Signing (Azure.CodeSigning.Dlib.dll and its .json)
#   GITENEITOR_SIGNTOOL                                 signtool.exe, if it is not in the Windows SDK (Artifact Signing needs 10.0.2261.755 or later)
#   GITENEITOR_SIGN_TIMESTAMP                           the timestamp server, if the default one is not wanted
param([Parameter(Mandatory = $true)][string]$File)
$ErrorActionPreference = 'Stop'

$signtool = $env:GITENEITOR_SIGNTOOL
if (-not $signtool) {
    $signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
}
if (-not $signtool) { throw 'signtool.exe not found: install the Windows SDK or set GITENEITOR_SIGNTOOL.' }

if ($env:GITENEITOR_SIGN_DLIB) {
    $timestamp = if ($env:GITENEITOR_SIGN_TIMESTAMP) { $env:GITENEITOR_SIGN_TIMESTAMP } else { 'http://timestamp.acs.microsoft.com' }
    $arguments = @('sign', '/fd', 'SHA256', '/tr', $timestamp, '/td', 'SHA256',
        '/dlib', $env:GITENEITOR_SIGN_DLIB, '/dmdf', $env:GITENEITOR_SIGN_METADATA, $File)
} elseif ($env:GITENEITOR_SIGN_PFX) {
    $timestamp = if ($env:GITENEITOR_SIGN_TIMESTAMP) { $env:GITENEITOR_SIGN_TIMESTAMP } else { 'http://timestamp.digicert.com' }
    $arguments = @('sign', '/fd', 'SHA256', '/tr', $timestamp, '/td', 'SHA256',
        '/f', $env:GITENEITOR_SIGN_PFX, '/p', $env:GITENEITOR_SIGN_PFX_PASSWORD, $File)
} else {
    throw 'Neither GITENEITOR_SIGN_DLIB nor GITENEITOR_SIGN_PFX is set.'
}

# signtool prints the file and the result, never the password.
& $signtool @arguments
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
