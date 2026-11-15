@echo off

setlocal
cd /d "%~dp0backend"
if not exist "..\logs" mkdir "..\logs"

rem Port is not defined here: ai-team decides it (serve --port, default 8787, see backend/src/cli.rs).
rem Do not add "set PORT=..." here: agents and the projects they start inherit it.
rem Old instances are stopped by image name instead, so no port shows up in this script.
echo [backend] stopping old ai-team.exe
taskkill /F /T /IM ai-team.exe >nul 2>&1

rem Wait until the image is really gone: a process that is still exiting keeps
rem ai-team.exe locked, and the linker cannot overwrite it.
set /a waited=0
:wait_gone
tasklist /FI "IMAGENAME eq ai-team.exe" 2>nul | find /I "ai-team.exe" >nul
if errorlevel 1 goto build
set /a waited+=1
if %waited% GEQ 15 goto build
ping -n 2 127.0.0.1 >nul
goto wait_gone

:build
rem Build output has its own file. Appending to ..\logs\backend.log fails while the
rem running instance still holds it, and cmd then skips the whole command without
rem touching the error code, so the old binary was silently relaunched.
echo [backend] building, output: ..\logs\build.log
cargo build > "..\logs\build.log" 2>&1
if errorlevel 1 (
    echo [backend] build failed, see logs\build.log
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
