#Requires -Version 5.1
<#
.SYNOPSIS
Sign the exact bytes of a reviewed Deep proposal with the current user's key.
.DESCRIPTION
Use ExpectedSha256 to pin the reviewed bytes before signing. Only sign
proposals prepared and reviewed in your own trusted environment.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string] $PrivateKey,
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string] $Proposal,
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string] $Signature,
    [ValidatePattern('^[a-fA-F0-9]{64}$')][string] $ExpectedSha256
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security

$privatePath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PrivateKey)
$proposalPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Proposal)
$signaturePath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Signature)
$content = [IO.File]::ReadAllBytes($proposalPath)
$hasher = [Security.Cryptography.SHA256]::Create()
try {
    $digest = $hasher.ComputeHash($content)
} finally {
    $hasher.Dispose()
}
$hex = [BitConverter]::ToString($digest).Replace('-', '')
if ($ExpectedSha256 -and $ExpectedSha256 -ne $hex) {
    throw 'The proposal does not match the reviewed SHA-256.'
}

$encrypted = [IO.File]::ReadAllBytes($privatePath)
$clear = [Security.Cryptography.ProtectedData]::Unprotect(
    $encrypted, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser
)
$key = $null
$ecdsa = $null
try {
    $key = [Security.Cryptography.CngKey]::Import(
        $clear, [Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob
    )
    if ($key.Algorithm.Algorithm -ne 'ECDSA_P256') { throw 'Expected an ECDSA P-256 key.' }
    $ecdsa = [Security.Cryptography.ECDsaCng]::new($key)
    $signed = $ecdsa.SignHash($digest)
    if ($signed.Length -ne 64 -or -not $ecdsa.VerifyHash($digest, $signed)) {
        throw 'Signature self-check failed.'
    }
} finally {
    [Array]::Clear($clear, 0, $clear.Length)
    if ($null -ne $ecdsa) { $ecdsa.Dispose() }
    if ($null -ne $key) { $key.Dispose() }
}

$output = [IO.File]::Open($signaturePath, 'CreateNew', 'Write', 'None')
try {
    $output.Write($signed, 0, $signed.Length)
} finally {
    $output.Dispose()
}
Write-Output "Signed proposal SHA-256 $hex"
