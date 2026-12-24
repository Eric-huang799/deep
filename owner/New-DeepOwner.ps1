#Requires -Version 5.1
<#
.SYNOPSIS
Create one P-256 owner keypair in a trusted Windows account.
.DESCRIPTION
Keep the DPAPI-protected private file outside all agent-accessible locations.
Both paths must be new files in existing directories.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string] $PrivateKey,
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string] $PublicKey
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security

$privatePath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PrivateKey)
$publicPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PublicKey)
if ($privatePath -eq $publicPath) { throw 'Choose distinct public and private files.' }
foreach ($target in @($privatePath, $publicPath)) {
    if (Test-Path -LiteralPath $target) { throw "Refusing to overwrite $target" }
    if (-not [IO.Directory]::Exists([IO.Path]::GetDirectoryName($target))) {
        throw "Parent directory does not exist for $target"
    }
}

$ecdsa = [Security.Cryptography.ECDsaCng]::new(256)
$clear = $null
$privateOut = $null
$publicOut = $null
try {
    $public = $ecdsa.Key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
    $clear = $ecdsa.Key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
    $encrypted = [Security.Cryptography.ProtectedData]::Protect(
        $clear, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser
    )
    # CreateNew is the authoritative no-overwrite check even if a path changed.
    $privateOut = [IO.File]::Open($privatePath, 'CreateNew', 'Write', 'None')
    $publicOut = [IO.File]::Open($publicPath, 'CreateNew', 'Write', 'None')
    $privateOut.Write($encrypted, 0, $encrypted.Length)
    $publicOut.Write($public, 0, $public.Length)
} finally {
    if ($null -ne $clear) { [Array]::Clear($clear, 0, $clear.Length) }
    $ecdsa.Dispose()
    if ($null -ne $privateOut) { $privateOut.Dispose() }
    if ($null -ne $publicOut) { $publicOut.Dispose() }
}

$hasher = [Security.Cryptography.SHA256]::Create()
try {
    $fingerprint = [BitConverter]::ToString($hasher.ComputeHash($public)).Replace('-', '')
} finally {
    $hasher.Dispose()
}
Write-Output "Owner public key SHA-256 $fingerprint"
