#Requires -Version 5.1
# End-to-end acceptance on a new, disposable local fixture. All keys are test keys.
param([Parameter(Mandatory)][string]$Scratch, [string]$Exe, [string]$OldExe, [switch]$Large)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (Get-Variable PSNativeCommandUseErrorActionPreference -ErrorAction SilentlyContinue) {
    $PSNativeCommandUseErrorActionPreference = $false
}
$release = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $release 'deep.exe' }
$deep = (Resolve-Path -LiteralPath $Exe).Path
if ($OldExe) { $old = (Resolve-Path -LiteralPath $OldExe).Path }
$work = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Scratch)
if (Test-Path -LiteralPath $work) { throw 'Use a fresh directory' }
New-Item -ItemType Directory -Path $work | Out-Null
$script:total = 0
$script:negative = 0
$script:timings = @()
$largeSummary = $null
function Invoke-WorkspaceCommand {
    param([string]$Expect,[string[]]$Arguments)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $line = & $deep @Arguments
    $timer.Stop()
    $status = $LASTEXITCODE
    $reply = $line | ConvertFrom-Json
    if (($Expect -eq 'ok' -and ($status -ne 0 -or -not $reply.ok)) -or
        ($Expect -ne 'ok' -and ($status -ne 1 -or $reply.ok -or $reply.code -ne $Expect))) {
        throw "Expected $Expect from $Arguments, got $line"
    }
    $script:total += 1
    if ($Expect -ne 'ok') { $script:negative += 1 }
    if ($Arguments -contains 'large') {
        $script:timings += [pscustomobject]@{
            action=$Arguments[1]
            operation=if ($Arguments[1] -in 'propose','apply') { $Arguments[5] } else { $Arguments[1] }
            wall_ms=[Math]::Round($timer.Elapsed.TotalMilliseconds,3)
            expected=$Expect
        }
    }
    return $reply
}
function Assert-Workspace([bool]$Expected, [string]$Message) {
    if (-not $Expected) { throw $Message }
}
function New-WorkspaceSignature([string]$Who,[string]$Tag,[string[]]$Command,[string]$Project = 'market') {
    $p = Invoke-WorkspaceCommand ok (@('ws','propose',$Project,"$Who.pub","$Tag.txt") + $Command)
    Assert-Workspace (-not $p.published -and $p.proposal_sha256 -eq (Get-FileHash -LiteralPath "$Tag.txt").Hash) 'untrusted proposal'
    & "$release\owner\Sign-DeepProposal.ps1" -PrivateKey "$Who.dpapi" -Proposal "$Tag.txt" -ExpectedSha256 $p.proposal_sha256 -Signature "$Tag.sig" | Out-Null
}
function Submit-Workspace([string]$Who,[string]$Tag,[string[]]$Command,[string]$Project = 'market') {
    New-WorkspaceSignature $Who $Tag $Command $Project
    $r = Invoke-WorkspaceCommand ok (@('ws','apply',$Project,"$Who.pub","$Tag.sig") + $Command)
    Assert-Workspace ($r.published -and $r.proposal_sha256 -eq (Get-FileHash -LiteralPath "$Tag.txt").Hash) 'applied the wrong proposal'
    return $r
}
function Write-WorkspaceText([string]$Name,[string]$Text) {
    [IO.File]::WriteAllText((Join-Path $work $Name),$Text,[Text.UTF8Encoding]::new($false))
}
Push-Location -LiteralPath $work
try {
    foreach ($id in 'owner','agent','other') {
        & "$release\owner\New-DeepOwner.ps1" -PrivateKey "$id.dpapi" -PublicKey "$id.pub" | Out-Null
    }
    foreach ($dir in 'market','other_market','plain') {
        Copy-Item -Recurse -LiteralPath "$release\examples\market" -Destination $dir
        $init = @('ws','init',$dir,'v0')
        if ($dir -ne 'plain') { $init += @('--owner','owner.pub') }
        $null = Invoke-WorkspaceCommand ok $init
    }
    $anchor = Invoke-WorkspaceCommand ok @('ws','policy','market')
    $other = Invoke-WorkspaceCommand ok @('ws','policy','other_market')
    Assert-Workspace ($anchor.requires_signature -and $anchor.owner_sha256 -eq (Get-FileHash owner.pub).Hash -and $anchor.workspace_id -ne $other.workspace_id) 'identity not pinned'
    Assert-Workspace (-not (Invoke-WorkspaceCommand ok @('ws','policy','plain')).requires_signature) 'plain project changed'
    $null = Invoke-WorkspaceCommand E_OWNER @('ws','propose','plain','owner.pub','plain.txt','grant','v0','v1','base','agent.pub')
    foreach ($op in 'patch','merge','batch','replace','rollback','upgrade') {
        $null = Invoke-WorkspaceCommand E_OWNER @('ws',$op,'market','v0','v1')
    }
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','market','agent.pub','denied.txt','patch','v0','v1','base.price.list','market/list.body')
    $grant = @('grant','v0','v1','base','agent.pub')
    New-WorkspaceSignature owner g $grant
    $null = Invoke-WorkspaceCommand E_SIGNATURE (@('ws','apply','other_market','owner.pub','g.sig') + $grant)
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','apply','market','owner.pub','g.sig','grant','v0','v1','supply','agent.pub')
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','apply','market','owner.pub','g.sig','grant','v0','v1','base','other.pub')
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','apply','market','owner.pub','g.sig','grant','v0','v2','base','agent.pub')
    $null = Invoke-WorkspaceCommand ok (@('ws','apply','market','owner.pub','g.sig') + $grant)
    $null = Invoke-WorkspaceCommand E_STALE (@('ws','apply','market','owner.pub','g.sig') + $grant)
    $policy = Invoke-WorkspaceCommand ok @('ws','policy','market')
    Assert-Workspace ($policy.grants[0].package -eq 'base' -and $policy.grants[0].key_sha256 -eq (Get-FileHash agent.pub).Hash) 'wrong delegation'
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','market','agent.pub','denied.txt','grant','v1','v2','supply','other.pub')
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','market','agent.pub','denied.txt','rollback','v1','v2','v0')
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','market','agent.pub','denied.txt','rollback','v1','v2','v0','retail')
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','market','agent.pub','denied.txt','patch','v1','v2','supply.app.main','market/list.body')
    Write-WorkspaceText 'bad.plan' "base.price.list market/list.body`nretail.app.main market/promo.body`n"
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','market','agent.pub','denied.txt','batch','v1','v2','bad.plan')
    $null = Invoke-WorkspaceCommand E_FROZEN @('ws','propose','market','owner.pub','denied.txt','patch','v1','v2','base.checks.test_amount','market/list.body')
    Write-WorkspaceText 'joint.plan' "base.price.list market/expensive.body`nbase.price.promo market/promo.body`n"
    $null = Invoke-WorkspaceCommand E_TEST @('ws','propose','market','agent.pub','denied.txt','batch','v1','v2','joint.plan')
    $null = Invoke-WorkspaceCommand E_POLICY @('--backend','vm','ws','propose','market','agent.pub','denied.txt','patch','v1','v2','base.price.list','market/list.body')
    Assert-Workspace (-not (Test-Path denied.txt)) 'failed proposal published'
    $patch = @('patch','v1','v2','base.price.list','market/list.body')
    New-WorkspaceSignature agent a $patch
    New-WorkspaceSignature agent b @('merge','v1','v3','base.price.promo','market/promo.body')
    Write-WorkspaceText 'edited.body' '{ return 106; }'
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','apply','market','agent.pub','a.sig','patch','v1','v2','base.price.list','edited.body')
    $null = Invoke-WorkspaceCommand E_SIGNATURE (@('ws','apply','market','owner.pub','a.sig') + $patch)
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','apply','market','agent.pub','a.sig','merge','v1','v2','base.price.list','market/list.body')
    $lines = @('patch v1 v2 base.price.list market/list.body','--compact apply agent.pub a.sig patch v1 v2 base.price.list market/list.body','policy','quit') | & $deep ws serve market
    $replies = @($lines | ForEach-Object { $_ | ConvertFrom-Json })
    Assert-Workspace ($replies.Count -eq 4 -and $replies[0].code -eq 'E_OWNER' -and $replies[1].published -and $replies[1].value -eq 181 -and $replies[2].verified_signatures -eq 2) 'serve bypass or publication failure'
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','apply','market','agent.pub','b.sig','merge','v1','v3','base.price.promo','market/promo.body')
    $r = Submit-Workspace agent c @('merge','v1','v3','base.price.promo','market/promo.body')
    Assert-Workspace ($r.rebased -and $r.value -eq 190) 'signed merge'
    $r = Submit-Workspace agent d @('rollback','v3','v4','v0','base.price.list')
    Assert-Workspace ($r.value -eq 181) 'scoped rollback'
    $r = Submit-Workspace agent e @('batch','v4','v5','market/edits.plan')
    Assert-Workspace ($r.edits -eq 2 -and $r.value -eq 190) 'signed batch'
    $r = Submit-Workspace agent f @('replace','v5','v6','base.price','market/packages/base/price.deep')
    Assert-Workspace ($r.value -eq 171) 'signed replace'
    New-WorkspaceSignature agent wait @('merge','v6','late','base.price.list','market/list.body')
    $null = Submit-Workspace owner cut @('revoke','v6','v7','base','agent.pub')
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','apply','market','agent.pub','wait.sig','merge','v6','late','base.price.list','market/list.body')
    $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','market','agent.pub','denied.txt','patch','v7','v8','base.price.list','market/list.body')
    $r = Submit-Workspace owner reset @('rollback','v7','v8','v3')
    Assert-Workspace ($r.value -eq 190) 'owner rollback'
    $null = Invoke-WorkspaceCommand ok @('ws','checkpoint','market')
    $policy = Invoke-WorkspaceCommand ok @('ws','policy','market')
    Assert-Workspace ($policy.grants.Count -eq 0 -and $policy.verified_signatures -eq 8 -and $policy.workspace_id -eq $anchor.workspace_id) 'rollback revived permissions or lost identity'
    $past = Invoke-WorkspaceCommand ok @('ws','policy','market','v3')
    Assert-Workspace ($past.grants.Count -eq 1 -and $past.signer_sha256 -eq (Get-FileHash agent.pub).Hash -and $past.proposal_sha256 -eq (Get-FileHash c.txt).Hash) 'earlier approval not preserved'
    Assert-Workspace ($past.proposal -ceq (Get-Content -Raw -LiteralPath c.txt) -and $past.signature_hex.Length -eq 128) 'altered receipt'
    Assert-Workspace ((Invoke-WorkspaceCommand ok @('ws','audit','market','v3')).evidence_match) 'historical evidence'
    $r = Invoke-WorkspaceCommand ok @('ws','audit','market')
    Assert-Workspace ($r.evidence_match -and $r.signatures_verified) 'audit current'
    Copy-Item -Recurse -LiteralPath 'market' -Destination 'damaged'
    $head = Get-Content -Raw -LiteralPath 'damaged/.deep-work/HEAD'
    $manifest = Get-Content -Raw -LiteralPath "damaged/.deep-work/objects/$head"
    $fixture = $manifest.Replace('deep-w6 v8 ','deep-w6 forged ')
    Write-WorkspaceText 'manifest.txt' $fixture
    $id = (Get-FileHash -LiteralPath 'manifest.txt').Hash.ToLowerInvariant()
    Copy-Item -LiteralPath 'manifest.txt' -Destination "damaged/.deep-work/objects/$id"
    Write-WorkspaceText 'damaged/.deep-work/HEAD' $id
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','status','damaged')
    $null = Invoke-WorkspaceCommand E_SIGNATURE @('ws','index-info','damaged','--full')
    Copy-Item -Recurse -LiteralPath 'market' -Destination 'loose'
    Write-WorkspaceText "loose/.deep-work/objects/$head" 'damaged'
    $null = Invoke-WorkspaceCommand E_INTEGRITY @('ws','audit','loose')
    if ($OldExe) {
        Copy-Item -Recurse -LiteralPath "$release\examples\market" -Destination 'legacy'
        $oldReply = & $old ws init legacy previous | ConvertFrom-Json
        Assert-Workspace ($oldReply.ok) 'legacy init'
        $null = Invoke-WorkspaceCommand E_POLICY @('ws','patch','legacy','previous','v0','base.price.list','market/list.body')
        $null = Invoke-WorkspaceCommand ok @('ws','upgrade','legacy','previous','v0','--owner','owner.pub')
        $null = Invoke-WorkspaceCommand E_OWNER @('ws','patch','legacy','v0','v1','base.price.list','market/list.body')
        $null = Submit-Workspace owner upgraded @('patch','v0','v1','base.price.list','market/list.body') legacy
        Assert-Workspace (-not (Invoke-WorkspaceCommand ok @('ws','policy','legacy','previous')).requires_signature) 'prior version was unsigned'
        Assert-Workspace ((Invoke-WorkspaceCommand ok @('ws','audit','legacy')).signatures_verified) 'upgrade audit'
        if ((& $old --version) -eq 'Deep 0.6.0') {
            Copy-Item -Recurse -LiteralPath "$release\examples\market" -Destination 'signedold'
            $previous = & $old ws init signedold before --owner owner.pub | ConvertFrom-Json
            Assert-Workspace ($previous.ok) 'old signed init'
            $current = $deep
            try {
                $deep = $old
                $null = Submit-Workspace owner oldgrant @('grant','before','signed','base','agent.pub') signedold
            } finally { $deep = $current }
            $null = Invoke-WorkspaceCommand E_OWNER @('ws','upgrade','signedold','signed','no')
            $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','signedold','agent.pub','no.txt','upgrade','signed','refused')
            $null = Submit-Workspace owner signedup @('upgrade','signed','after') signedold
            $null = Submit-Workspace agent inherited @('patch','after','later','base.price.list','market/list.body') signedold
            $after = Invoke-WorkspaceCommand ok @('ws','policy','signedold')
            Assert-Workspace ($after.workspace_id -eq $previous.workspace_id -and $after.verified_signatures -eq 3) 'signed history must survive'
            Assert-Workspace ((Invoke-WorkspaceCommand ok @('ws','policy','signedold','signed')).verified_signatures -eq 1) 'signed history prefix'
            Assert-Workspace ((Invoke-WorkspaceCommand ok @('ws','audit','signedold','later')).signatures_verified) 'signed upgrade audit'
        }
    }
    if ($Large) {
        $generate = @'
import sys, json
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import mega_gen as m
info = m.generate(Path('large'))
Path('delta.body').write_bytes(m.body(m.target(),71).encode())
info['old'] = m.values()
info['new'] = m.values({m.target():71})
print(json.dumps(info))
'@
        $model = $generate | python -B - "$release\experiment" | ConvertFrom-Json
        Assert-Workspace ($LASTEXITCODE -eq 0 -and $model.functions -eq 104373) 'large model'
        $start = Invoke-WorkspaceCommand ok @('ws','init','large','r0','--owner','owner.pub')
        $null = Submit-Workspace owner authorize @('grant','r0','r1','shop000','agent.pub') large
        $null = Invoke-WorkspaceCommand E_SCOPE @('ws','propose','large','agent.pub','denied.txt','patch','r1','r2','shop001.book00.line000','delta.body')
        $t = [Diagnostics.Stopwatch]::StartNew()
        $change = Submit-Workspace agent adjust @('patch','r1','r2','shop000.book00.line000','delta.body') large
        $patchTime = [Math]::Round($t.Elapsed.TotalMilliseconds,3)
        $t.Restart()
        $restore = Submit-Workspace agent restore @('rollback','r2','r3','r0','shop000.book00.line000') large
        $restoreTime = [Math]::Round($t.Elapsed.TotalMilliseconds,3)
        $null = Submit-Workspace owner withdraw @('revoke','r3','r4','shop000','agent.pub') large
        $audit = Invoke-WorkspaceCommand ok @('ws','audit','large','r2')
        $policy = Invoke-WorkspaceCommand ok @('ws','policy','large')
        Assert-Workspace ($start.state -eq $restore.state -and $change.state -eq $audit.state -and $audit.evidence_match) 'state mismatch'
        Assert-Workspace ($change.verified -eq 4 -and $restore.verified -eq 4 -and $audit.verified -eq 154) 'unexpected closure'
        Assert-Workspace ($policy.grants.Count -eq 0 -and $policy.verified_signatures -eq 4) 'missing withdrawal'
        foreach ($p in $model.old.PSObject.Properties.Name) {
            Assert-Workspace ($model.old.$p -eq $start.values.$p -and $model.old.$p -eq $restore.values.$p) 'wrong restored package'
            Assert-Workspace ($model.new.$p -eq $change.values.$p -and $model.new.$p -eq $audit.values.$p) 'wrong modified package'
        }
        $largeSummary = [pscustomobject]@{
            functions=$model.functions;code_lines=$model.code_lines;packages=$model.packages;source_sha256=$model.source_sha256
            signed_patch_ms=$patchTime;signed_rollback_ms=$restoreTime;verified_signatures=$policy.verified_signatures
            verified_patch=$change.verified;verified_rollback=$restore.verified;audited=$audit.verified
            before=$start.value;changed=$change.value;restored=$restore.value
            first_state=$start.state;modified_state=$change.state;restored_state=$restore.state
            commands=$script:timings
        }
    }
    [pscustomobject]@{verified=$true;commands=$script:total;rejections=$script:negative;session_commands=4;head='v8';verified_signatures=8;legacy_upgrade=[bool]$OldExe;historical_audit=$true;scope_revoked=$true;integrity_checked=$true;exe_sha256=(Get-FileHash -LiteralPath $deep).Hash.ToLowerInvariant();large=$largeSummary} | ConvertTo-Json -Depth 6 -Compress
} finally {
    Pop-Location
}
