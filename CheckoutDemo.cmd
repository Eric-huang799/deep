@echo off
setlocal
pushd "%~dp0" || exit /b 1
set "shop=Checkout-%RANDOM%-%RANDOM%"
echo Deep 0.7.0   ^|   UTF-8 orders, contracts, one function edit and rollback
if exist "%shop%" goto failed
xcopy /I /E /Q "examples\checkout" "%shop%" >nul || goto failed
.\deep.exe --compact init "%shop%" v0 || goto failed
.\deep.exe context "%shop%" pricing.discount || goto failed
echo This invalid discount must be rejected with E_UNPROVEN.
.\deep.exe --compact patch "%shop%" v0 blocked pricing.discount examples\checkout\bad.body
if not errorlevel 1 goto failed
echo Warm session: look for compiled_count 9, 1, 0.
.\deep.exe --compact serve "%shop%" < "examples\checkout.session" || goto failed
echo Read historical version v1 after restoring v2.
.\deep.exe --compact stream "%shop%" v1 app.quote < "examples\checkout\orders.txt" || goto failed
.\deep.exe --compact audit "%shop%" v2 || goto failed
echo Expected payable in cents: 2520, 2100, 2520.
echo Inspect the history with .\deep.exe log %shop%
popd
if "%~1"=="" pause
exit /b 0
:failed
echo Demo failed. Use a writable directory and an extracted distribution.
popd
if "%~1"=="" pause
exit /b 1
