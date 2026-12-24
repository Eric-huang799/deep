@echo off
setlocal
pushd "%~dp0" || exit /b 1
set "ws=Typed-%RANDOM%-%RANDOM%"
echo Deep 0.12.0   ^|   Rust-like surface, zero-interference guarantees, Option/Result ports, ws invoke
if exist "%ws%" goto failed
xcopy /I /E /Q "examples\warehouse-ws" "%ws%" >nul || goto failed
.\deep.exe --compact --select billing,desk ws init "%ws%" v0 --locked || goto failed
.\deep.exe --compact ws patch "%ws%" v0 v1 billing.app.quote examples\warehouse-ws\reduced-full.body || goto failed
.\deep.exe --compact ws merge "%ws%" v0 v2 orders2.app.order examples\warehouse-ws\tier.body || goto failed
echo Expected rejection: reserve above gross in billing.quote
.\deep.exe --compact ws patch "%ws%" v2 blocked billing.app.quote examples\warehouse-ws\bad.body
if not errorlevel 1 goto failed
.\deep.exe --compact ws rollback "%ws%" v2 v3 v0 billing.app.quote || goto failed
.\deep.exe --compact ws audit "%ws%" v3 || goto failed
.\deep.exe --compact ws invoke "%ws%" v3 stock.app.parse "text:bolt|4|275" || goto failed
.\deep.exe ws export "%ws%" v3 "%ws%-snapshot" || goto failed
.\deep.exe --compact ws init "%ws%-snapshot" imported || goto failed
echo Expected after rollback: 3375 available, tier preferred kept, imported state identical.
echo Inspect the history with .\deep.exe ws log %ws%
popd
if "%~1"=="" pause
exit /b 0
:failed
echo Demo failed. Use a writable directory and an extracted distribution.
popd
if "%~1"=="" pause
exit /b 1
