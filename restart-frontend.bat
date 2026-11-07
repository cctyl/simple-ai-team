@echo off
setlocal
cd /d "%~dp0web"

rem 端口真正的来源是 web/vite.config.ts（server.port，8788）。
rem 这里只是为了「停掉旧的监听进程」要知道号，所以直接写死 8788：
rem 千万别用 set PORT=… —— 它会被子进程继承，把项目自己的端口顶掉。
if not exist "..\logs" mkdir "..\logs"

echo [frontend] stopping old process on port 8788
for /f "tokens=5" %%P in ('netstat -ano ^| findstr ":8788" ^| findstr "LISTENING"') do (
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

echo [frontend] done: http://127.0.0.1:8788  log: logs\frontend.log
exit /b 0
