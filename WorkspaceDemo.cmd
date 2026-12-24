@echo off
setlocal
pushd "%~dp0" || exit /b 1
set "ws=Trade-%RANDOM%-%RANDOM%"
echo Deep 0.12.0   ^|   named fields, independent edits, rollback and verification
if exist "%ws%" goto failed
xcopy /I /E /Q "examples\trade" "%ws%" >nul || goto failed
.\deep.exe --compact ws init "%ws%" v0 || goto failed
.\deep.exe --compact ws patch "%ws%" v0 v1 invoice.app.coupon examples\trade\coupon.body || goto failed
.\deep.exe --compact ws merge "%ws%" v0 v2 invoice.app.insured examples\trade\review.body || goto failed
.\deep.exe --compact ws rollback "%ws%" v2 v3 v0 invoice.app.coupon || goto failed
.\deep.exe --compact ws audit "%ws%" v3 || goto failed
echo Expected payout after rollback: 0 released, 11500 held.
echo Inspect the history with .\deep.exe ws log %ws%
popd
if "%~1"=="" pause
exit /b 0
:failed
echo Demo failed. Use a writable directory and an extracted distribution.
popd
if "%~1"=="" pause
exit /b 1
