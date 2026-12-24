#Requires -Version 5.1
# Use a new, private scratch directory. Test identities are never reused.
param([Parameter(Mandatory)][string]$Scratch, [string]$Exe)
$ErrorActionPreference = 'Stop'
$ErrorActionPreferenceNative = Get-Variable PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue
if ($null -ne $ErrorActionPreferenceNative) { $PSNativeCommandUseErrorActionPreference = $false }
$release = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $release 'deep.exe' }
$deep = (Resolve-Path -LiteralPath $Exe).Path
$work = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Scratch)
if (Test-Path -LiteralPath $work) { throw 'Select a new directory' }
New-Item -ItemType Directory -Path $work | Out-Null
$script:total = 0
function Invoke-DeepCase {
    param([string]$Expect, [string[]]$Arguments)
    $line = & $deep @Arguments
    $status = $LASTEXITCODE
    $reply = $line | ConvertFrom-Json
    if (($Expect -eq 'ok' -and ($status -ne 0 -or -not $reply.ok)) -or
        ($Expect -ne 'ok' -and ($status -ne 1 -or $reply.ok -or $reply.code -ne $Expect))) {
        throw "Expected $Expect from $Arguments, got $line"
    }
    $script:total += 1
    return $reply
}
function Set-TestSource([string]$Name,[string]$Source) {
    [IO.File]::WriteAllText((Join-Path $work $Name),$Source,[Text.UTF8Encoding]::new($false))
}
function Confirm-TestProposal([string]$Name,[string]$Key = 'owner') {
    $expected = (Get-FileHash -LiteralPath "$Name.txt").Hash
    & "$release\owner\Sign-DeepProposal.ps1" -PrivateKey "$Key.dpapi" -Proposal "$Name.txt" -Signature "$Name-$Key.sig" -ExpectedSha256 $expected | Out-Null
}
Push-Location -LiteralPath $work
try {
    foreach($who in 'owner','other') {
        & "$release\owner\New-DeepOwner.ps1" -PrivateKey "$who.dpapi" -PublicKey "$who.pub" | Out-Null
    }
    foreach($dir in 'project','twin','plain') {
        Copy-Item -Recurse -LiteralPath "$release\examples\start" -Destination $dir
        $cmd = @('init',$dir,'v1')
        if ($dir -ne 'plain') { $cmd += @('--owner','owner.pub') }
        $null = Invoke-DeepCase ok $cmd
    }
    $original = Invoke-DeepCase ok @('policy','project')
    if ($original.owner_sha256 -ne (Get-FileHash owner.pub).Hash -or $original.baseline -ne 'v1') {throw 'owner not pinned'}
    $null = Invoke-DeepCase ok @('export','project','v1','next')
    $newApp = 'module app; fn main()->Pair {return native.pair(front.pages(101),back.refund(99));}'
    Set-TestSource 'next/app.deep' $newApp
    Set-TestSource 'next/checks.deep' 'module checks; fn test_both()->Bool {return app.main()==native.pair(10,14);}'
    $null = Invoke-DeepCase E_FROZEN @('commit','project','v1','v2','next/checks.deep')
    $null = Invoke-DeepCase E_FROZEN @('commit','project','v1','v2','next/app.deep')
    $null = Invoke-DeepCase E_OWNER @('propose','plain','v1','v2','next','unowned.txt')
    $null = Invoke-DeepCase E_POLICY @('--backend','vm','propose','project','v1','v2','next','vm.txt')
    $p = Invoke-DeepCase ok @('propose','project','v1','v2','next','change.txt')
    if ($p.published -or $p.proposal_sha256 -ne (Get-FileHash change.txt).Hash) { throw 'proposal content' }
    Confirm-TestProposal 'change'
    Confirm-TestProposal 'change' 'other'
    $null = Invoke-DeepCase E_SIGNATURE @('rebaseline','project','v1','v2','next','change-other.sig')
    $null = Invoke-DeepCase E_SIGNATURE @('rebaseline','twin','v1','v2','next','change-owner.sig')
    $null = Invoke-DeepCase E_SIGNATURE @('rebaseline','project','v1','different','next','change-owner.sig')
    Set-TestSource 'next/app.deep' ($newApp + ' ')
    $null = Invoke-DeepCase E_SIGNATURE @('rebaseline','project','v1','v2','next','change-owner.sig')
    Set-TestSource 'next/app.deep' $newApp
    $null = Invoke-DeepCase E_POLICY @('--backend','native','rebaseline','project','v1','v2','next','change-owner.sig')
    if ((Invoke-DeepCase ok @('log','project')).head -ne 'v1') { throw 'rejection mutated HEAD' }
    $r = Invoke-DeepCase ok @('rebaseline','project','v1','v2','next','change-owner.sig')
    if ($r.value.first -ne 10 -or $r.value.second -ne 14) { throw 'Pair not returned' }
    $null = Invoke-DeepCase E_STALE @('rebaseline','project','v1','v2','next','change-owner.sig')
    Set-TestSource 'forbidden.body' '{return 2;}'
    $null = Invoke-DeepCase E_CONFLICT @('merge','project','v1','stale_merge','app.main','forbidden.body')
    $null = Invoke-DeepCase ok @('checkpoint','project')
    $idx = Invoke-DeepCase ok @('index-info','project')
    if ($idx.indexed -ne 2 -or $idx.head -ne 'v2') { throw 'owner index did not replay two signed versions' }
    $null = Invoke-DeepCase E_SIGNATURE @('rebaseline','project','v2','v3','next','change-owner.sig')
    if ((Invoke-DeepCase ok @('policy','project','v1')).baseline -ne 'v1') {throw 'historical baseline'}
    if ((Invoke-DeepCase ok @('policy','project')).baseline -ne 'v2') {throw 'active baseline'}
    $null = Invoke-DeepCase E_FROZEN @('rollback','project','v2','v3','v1')
    $null = Invoke-DeepCase E_TEST @('patch','project','v2','v3','front.pages',"$release\examples\patch\front.body")
    $lines = @('run','--compact run v1','run','quit') | & $deep serve project
    $values = @($lines | ForEach-Object {$_ | ConvertFrom-Json})
    if ($values.Count -ne 4 -or $values[0].value.first -ne 10 -or $values[1].value -ne 10014 -or
        $values[2].value.second -ne 14 -or $values[2].compiled.Count -ne 0) { throw 'historical worker contaminated active worker' }
    Set-TestSource 'next/checks.deep' 'module checks; fn test_both()->Bool {return false;}'
    $null = Invoke-DeepCase E_TEST @('propose','project','v2','v3','next','invalid.txt')
    if (Test-Path -LiteralPath 'invalid.txt') {throw 'proposal survived failure'}
    $null = Invoke-DeepCase ok @('revoke','project','v1','app')
    $null = Invoke-DeepCase E_REVOKED @('run','project','v1')
    $null = Invoke-DeepCase ok @('propose-lift','project','v2','v3','v1','app','lift.txt')
    Confirm-TestProposal 'lift'
    $null = Invoke-DeepCase E_SIGNATURE @('unrevoke','project','v2','v3','v1','app','change-owner.sig')
    $null = Invoke-DeepCase ok @('unrevoke','project','v2','v3','v1','app','lift-owner.sig')
    if ((Invoke-DeepCase ok @('run','project','v1')).value -ne 10014) {throw 'failed to lift'}
    $null = Invoke-DeepCase E_NOT_REVOKED @('propose-lift','project','v3','v4','v1','app','repeat.txt')
    $null = Invoke-DeepCase ok @('revoke','project','v1','app')
    $null = Invoke-DeepCase E_REVOKED @('run','project','v1')
    $null = Invoke-DeepCase E_SIGNATURE @('unrevoke','project','v3','v4','v1','app','lift-owner.sig')
    $null = Invoke-DeepCase ok @('run','project')
    if ((Invoke-DeepCase ok @('policy','project')).baseline -ne 'v2') { throw 'revocation changed baseline' }
    [pscustomobject]@{verified=$true;commands=$script:total;head='v3';baseline='v2';historical_read=$true;second_revocation=$true} | ConvertTo-Json -Compress
} finally {
    Pop-Location
}
