@echo off

setlocal
cd /d "%~dp0backend"
if not exist "..\logs" mkdir "..\logs"

rem 端口不在这里定义：ai-team 自己决定（`serve --port`，默认 8787，见 backend/src/cli.rs）。
rem 以前这里写 set "PORT=8787"，这个变量会被框架继承、再传给 agent 和它启动的项目进程，
rem 谁的项目也读 PORT 就会绑到框架的端口上。旧实例改为按进程名停掉，脚本里不再出现端口。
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
