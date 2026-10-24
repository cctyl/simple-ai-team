@echo off
setlocal
cd /d "%~dp0web"
set "PORT=5173"
if not exist "..\logs" mkdir "..\logs"

echo [frontend] stopping old process on port %PORT%
for /f "tokens=5" %%P in ('netstat -ano ^| findstr ":%PORT%" ^| findstr "LISTENING"') do (
    taskkill /F /T /PID %%P >nul 2>&1
)
ping -n 3 127.0.0.1 >nul

if not exist "node_modules" (
    echo [frontend] installing dependencies, output: ..\logs\frontend.log
    call npm install >> "..\logs\frontend.log" 2>&1
    if errorlevel 1 (
        echo [frontend] npm install failed, see logs\frontend.log
        exit /b 1
    )
)

echo [frontend] starting hidden
pythonw "..\scripts\launch.py" frontend
if errorlevel 1 (
    echo [frontend] launch failed
    exit /b 1
)

echo [frontend] done: http://127.0.0.1:%PORT%  log: logs\frontend.log
exit /b 0
