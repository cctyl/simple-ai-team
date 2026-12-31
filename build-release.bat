@echo off
setlocal
cd /d "%~dp0android"

if not exist "signing.properties" (
    echo [release] ERROR: android\signing.properties is missing.
    echo [release] Copy signing.properties.example and fill in the signing values.
    goto fail
)
if not exist "gradlew.bat" (
    echo [release] ERROR: gradlew.bat is missing.
    goto fail
)
if exist "D:\soft\jdk-17.0.21.0.2+1\bin\java.exe" set "JAVA_HOME=D:\soft\jdk-17.0.21.0.2+1"
if exist "D:\soft\jdk-17.0.19+10\bin\java.exe" set "JAVA_HOME=D:\soft\jdk-17.0.19+10"
if not exist "%JAVA_HOME%\bin\java.exe" (
    echo [release] ERROR: JDK 17 not found. Set JAVA_HOME to a JDK 17 installation.
    goto fail
)

echo [release] Building signed release APK...
call gradlew.bat assembleRelease -x lint -x lintVitalRelease --console=plain
if errorlevel 1 goto fail

set "APK=%CD%\app\build\outputs\apk\release\app-release.apk"
if not exist "%APK%" (
    echo [release] ERROR: build finished but app-release.apk was not found.
    dir "%CD%\app\build\outputs\apk\release"
    goto fail
)

echo [release] BUILD OK
echo [release] APK: %APK%
echo [release] Note: uninstall the debug build first if the signatures differ.
echo [release] Install: adb install "%APK%"
if /i not "%~1"=="/nopause" pause
exit /b 0

:fail
echo [release] BUILD FAILED
if /i not "%~1"=="/nopause" pause
exit /b 1
