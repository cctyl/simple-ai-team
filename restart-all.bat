@echo off
setlocal
cd /d "%~dp0"

echo [all] restarting backend
call "%~dp0restart-backend.bat"
if errorlevel 1 (
    echo [all] backend restart failed, see logs\backend.log
    exit /b 1
)

echo [all] restarting frontend
call "%~dp0restart-frontend.bat"
if errorlevel 1 (
    echo [all] frontend restart failed, see logs\frontend.log
    exit /b 1
)

echo [all] done: backend http://127.0.0.1:8787  frontend http://127.0.0.1:8788
exit /b 0
