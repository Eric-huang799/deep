@echo off
setlocal
pushd "%~dp0" || exit /b 1
set "project=Orders-%RANDOM%-%RANDOM%"
echo Deep 0.7.0    ^|    Two functions in one module
echo Pair fields: first = pages, second = refund in cents
echo.
mkdir "%project%" || goto failed
for %%F in (app billing checks) do copy /b "examples\orders\%%F.deep" "%project%\%%F.deep" >nul || goto failed
.\deep.exe --compact init "%project%" 1.2.1 >nul || goto failed
.\deep.exe --compact serve "%project%" < "examples\orders.session" || goto failed
.\deep.exe --compact run "%project%" 1.2.4 >nul || goto failed
echo.
echo 1.2.4 restored billing.pages only. The refund fix survived.
echo Inspect all four releases with  .\deep.exe log %project%
popd
if "%~1"=="" pause
exit /b 0
:failed
echo Demo failed. Check directory permissions and source files.
popd
if "%~1"=="" pause
exit /b 1
