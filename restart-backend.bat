@echo off
setlocal
cd /d "%~dp0backend"
set "PORT=8787"
if not exist "..\logs" mkdir "..\logs"

echo [backend] stopping old process on port %PORT%
for /f "tokens=5" %%P in ('netstat -ano ^| findstr ":%PORT%" ^| findstr "LISTENING"') do (
    taskkill /F /T /PID %%P >nul 2>&1
)
ping -n 3 127.0.0.1 >nul

echo [backend] building, output: ..\logs\backend.log
cargo build >> "..\logs\backend.log" 2>&1
if errorlevel 1 (
    echo [backend] build failed, see logs\backend.log
    exit /b 1
)

echo [backend] starting hidden
pythonw "..\scripts\launch.py" backend
if errorlevel 1 (
    echo [backend] launch failed
    exit /b 1
)

echo [backend] done: http://127.0.0.1:%PORT%  log: logs\backend.log
exit /b 0
