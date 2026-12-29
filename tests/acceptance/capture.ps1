# Run from repository root after cargo build --workspace --release --locked.
param([string]$BuildMode="release")
$ErrorActionPreference='Stop'
$root=(Get-Location).Path
$test=Join-Path $root ('.cache/qa-'+[guid]::NewGuid().ToString('N'))
[void](New-Item $test -ItemType Directory)
$clr=Join-Path $env:WINDIR 'Microsoft.NET/Framework64/v4.0.30319'
$refs='PresentationCore','PresentationFramework','WindowsBase','UIAutomationTypes','UIAutomationProvider'|ForEach-Object{"/r:$clr/WPF/$_.dll"}
$code=(Get-ChildItem crates/desktop/view/*.cs).FullName
& "$clr/csc.exe" /nologo /target:library /platform:x64 /codepage:65001 /define:ACCEPTANCE /r:System.Xaml.dll /r:System.Web.Extensions.dll /r:Accessibility.dll /r:System.Drawing.dll @refs "/out:$test\RustDeck.View.dll" @code (Get-Item -LiteralPath ".\tests\acceptance\Capture.cs").FullName
if($LASTEXITCODE){throw 'Acceptance build failed'}
Copy-Item target/$BuildMode/rustdeck.exe $test
Copy-Item assets/fonts $test -Recurse
Write-Output $test
# Isolate every profile/temp location the app or CLR might touch, not just
# LOCALAPPDATA, so the harness can never read or write the real profile.
$isolated=@{}
foreach($name in 'LOCALAPPDATA','APPDATA','TEMP','TMP','USERPROFILE','HOME'){
 $dir=Join-Path $test $name.ToLowerInvariant()
 [void](New-Item $dir -ItemType Directory)
 $isolated[$name]=[Environment]::GetEnvironmentVariable($name)
 [Environment]::SetEnvironmentVariable($name,$dir)
}
try{
 & "target/$BuildMode/rustdeck-console.exe" history --json | Out-Null
 if($LASTEXITCODE){throw 'Isolated history setup failed'}
 $db=Join-Path $env:LOCALAPPDATA 'ControlSurface/v1/data.sqlite3'
 if(!(Test-Path $db)){throw 'Missing isolated database'}
 # Only the disposable QA database gets this synthetic history event.
 $fixture=@'
import sys,json,time,sqlite3
from pathlib import Path
p=Path(sys.argv[1]).resolve()
assert p.parents[3].name.startswith("qa-") and p.parents[4].name==".cache"
now=int(time.time()*1000)
def obs(n):return dict(id="mouse.speed",value=n,raw=n,time=now,target="user")
event=dict(id="qa-conflict",time=now,source="manual",status="verified",profile=None,undo_of=None,items=[dict(before=obs(9),requested=7,verified=obs(7),status="verified",error=None)])
with sqlite3.connect(p) as db:
 db.execute("INSERT INTO runs(id,body) VALUES(?,?)",(event["id"],json.dumps(event)))
'@
 $fixture | python.exe - $db
 if($LASTEXITCODE){throw 'Fixture failed'}
 $p=Start-Process -FilePath "$test/rustdeck.exe" -WorkingDirectory $test -WindowStyle Hidden -PassThru
 if(!$p.WaitForExit(60000)){
  # Kill the whole tree; a timed-out harness must not orphan the app.
  & taskkill.exe /PID $p.Id /T /F | Out-Null
  [void]$p.WaitForExit(10000)
  throw "Timeout in QA PID $($p.Id); process tree killed"
 }
 if(Test-Path "$test/failure.txt"){throw (Get-Content "$test/failure.txt" -Raw)}
 # A nonzero exit is a failure even if passed.txt was written first.
 if($p.ExitCode -ne 0){throw "View tests exited with $($p.ExitCode)"}
 if(!(Test-Path "$test/passed.txt")){throw "View tests produced no passed.txt"}
 if((Get-Content "$test/passed.txt" -Raw).Trim() -ne 'Completed'){throw 'passed.txt content unexpected'}
 foreach($shot in 'home.png','all-controls.png','network.png','profiles.png','home-fa-dark.png'){
  $png=Join-Path $test $shot
  if(!(Test-Path $png) -or (Get-Item $png).Length -le 0){throw "Missing or empty capture $shot"}
 }
 if(!(Test-Path "$test/steps.log") -or (Get-Item "$test/steps.log").Length -le 0){throw 'Missing steps.log'}
 Get-Content "$test/passed.txt"
}finally{
 foreach($name in $isolated.Keys){[Environment]::SetEnvironmentVariable($name,$isolated[$name])}
}



