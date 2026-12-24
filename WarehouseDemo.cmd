@echo off
setlocal
pushd "%~dp0" || exit /b 1
set "lab=Warehouse-%RANDOM%-%RANDOM%"
set "src=examples\warehouse"
if exist "%lab%" goto failed
echo Deep 0.12.0 ^| Local packages, verified invoices and saved stock
.\deep.exe --compact pkg check "%src%" || goto failed
.\deep.exe --compact pkg build "%src%" "%lab%" v0 || goto failed
echo Expected rejection at app.hold(37)
.\deep.exe --compact patch "%lab%" v0 blocked rates.amount "%src%\bad.body"
if not errorlevel 1 goto failed
.\deep.exe --compact task "%lab%" v0 app.invoice "%src%\orders.txt" "%lab%\v0.jsonl" 2 || goto failed
.\deep.exe --compact patch "%lab%" v0 v1 rates.amount "%src%\reduced.body" || goto failed
.\deep.exe --compact task "%lab%" v1 app.invoice "%src%\orders.txt" "%lab%\v1.jsonl" 2 || goto failed
.\deep.exe --compact rollback "%lab%" v1 v2 v0 rates.amount || goto failed
.\deep.exe --compact task "%lab%" v2 app.invoice "%src%\orders.txt" "%lab%\v2.jsonl" 2 || goto failed
fc.exe /b "%lab%\v0.jsonl" "%lab%\v2.jsonl" >nul || goto failed
.\deep.exe --compact fold "%lab%" v2 stock.move "%src%\orders.txt" "%lab%\stock1.txt" || goto failed
.\deep.exe --compact fold "%lab%" v2 stock.move "%src%\more.txt" "%lab%\stock2.txt" "%lab%\stock1.txt" || goto failed
.\deep.exe --compact audit "%lab%" v2 || goto failed
echo Restored invoices are byte-identical. Open %lab% to inspect both stock files and three JSONL files.
popd
if "%~1"=="" pause
exit /b 0
:failed
echo Demo failed. Extract to a writable directory and check the preceding JSON response.
popd
if "%~1"=="" pause
exit /b 1
