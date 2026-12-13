# Requires PowerShell 7. Reads only. Run against an existing Pulse instance.
param([ValidateRange(1024,65535)][int] $Port=49731, [int] $MinimumCards=0)
$ErrorActionPreference='Stop'
$base="http://127.0.0.1:$Port"
function Get-PulseSample([string] $Suffix='') {
    Invoke-RestMethod -Uri "$base/api/live$Suffix" -Headers @{'X-Pulse'='1'} -TimeoutSec 5
}
function Confirm-PulseDenied([hashtable]$Headers,[string]$Method) {
    $res=Invoke-WebRequest -Uri "$base/api/live" -Headers $Headers -Method $Method -SkipHttpErrorCheck -TimeoutSec 5
    if($res.StatusCode -ne 403){throw 'Access restrictions failed'}
}
foreach($path in '/','/app.js','/ui.css','/mark.svg'){
    $res=Invoke-WebRequest -Uri ($base+$path) -Headers @{'Accept-Encoding'='br'} -TimeoutSec 6
    if($res.StatusCode -ne 200 -or $res.Content.Length -lt 100){throw "Missing $path"}
    if($path -eq '/' -and $res.Content -notmatch '<title>Pulse'){throw 'Title missing'}
}
Confirm-PulseDenied @{} 'Get'
Confirm-PulseDenied @{'X-Pulse'='1';Origin='https://example.invalid'} 'Get'
Confirm-PulseDenied @{'X-Pulse'='1'} 'Post'
$first=Get-PulseSample
Start-Sleep -Milliseconds 2200
$after=Get-PulseSample "?epoch=$($first.epoch)&after=$($first.sample.now.time)"
$s=$after.sample
if($s.now.time -le $first.sample.now.time -or $after.points.Count -lt 1){throw 'Sampling stopped'}
if($after.points[0][0] -le $first.sample.now.time -or $after.points[-1][0] -ne $s.now.time){throw 'Delta history failed'}
if($first.points.Count -gt 601){throw 'History too long'}
if($null -eq $s.now.cpu -or $s.now.cpu -lt 0 -or $s.now.cpu -gt 100 -or $s.now.ram -le 0 -or $s.now.ram -gt $s.ramTotal){throw 'CPU or RAM out of range'}
$cards=@($s.cards|ForEach-Object {$_.id})
if($cards.Count -lt $MinimumCards -or @($cards|Select-Object -Unique).Count -ne $cards.Count){throw 'Missing or duplicate adapters'}
foreach($card in $s.cards){
    $point=$after.points[-1][3].($card.id)
    if($point.Count -ne 3 -or $point[0] -ne $card.usage -or $point[1] -ne $card.used -or $point[2] -ne $card.shared){throw 'Card/history mismatch'}
    if($null -ne $card.usage -and ($card.usage -lt 0 -or $card.usage -gt 100)){throw 'Invalid GPU rate'}
}
$ids=@($s.sessions|Where-Object {-not $_.isAgent}|ForEach-Object {$_.id})
if(@($ids|Select-Object -Unique).Count -ne $ids.Count){throw 'Duplicate sessions'}
if(@($s.processes|Group-Object pid|Where-Object {$_.Count -ne 1}).Count){throw 'Duplicate PIDs'}
foreach($p in $s.processes){
    if($p.owner -and ($p.owner -notin $ids -or -not $p.tag)){throw 'No session for PID'}
    foreach($gpu in $p.cards.PSObject.Properties){
        if($gpu.Name -notin $cards -or $gpu.Value.Count -ne 3){throw 'Wrong device key'}
    }
}
foreach($group in $s.processes|Where-Object owner|Group-Object owner){
    $row=$after.points[-1][4].($group.Name)
    if(-not $row){throw 'Missing group history'}
    foreach($id in $cards){
        $parts=@($group.Group | Where-Object {$null -ne $_.cards.$id})
        if(-not $parts.Count){continue}
        foreach($i in 0,1,2){
            $values=@($parts|ForEach-Object {$_.cards.$id[$i]}|Where-Object {$null -ne $_})
            $actual=$row[2].$id[$i]
            if(-not $values.Count){if($null -ne $actual){throw 'Missing values became zero'};continue}
            $expected=if($i -eq 0){($values|Measure-Object -Maximum).Maximum}else{($values|Measure-Object -Sum).Sum}
            if($null -eq $actual -or [math]::Abs($expected-$actual) -gt (0.01*($values.Count+1))){throw 'Inconsistent group total'}
        }
    }
}
if($s.warning){Write-Warning $s.warning}
Write-Output "PASS | $($cards.Count) GPUs | $($ids.Count) chats | $($s.processes.Count) processes | $(@($s.processes|Where-Object owner).Count) linked"
