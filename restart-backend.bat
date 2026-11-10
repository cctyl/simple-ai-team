@echo off

setlocal
cd /d "%~dp0backend"
if not exist "..\logs" mkdir "..\logs"

rem Port is not defined here: ai-team decides it (serve --port, default 8787, see backend/src/cli.rs).
rem Do not add "set PORT=..." here: agents and the projects they start inherit it.
rem Old instances are stopped by image name instead, so no port shows up in this script.
echo [backend] stopping old ai-team.exe
taskkill /F /T /IM ai-team.exe >nul 2>&1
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

echo [backend] done, log: logs\backend.log
exit /b 0
