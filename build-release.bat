@echo off
rem The release build on this computer: .\release made by .github\scripts\build.mjs, the build the release runs, from
rem what .github\release.json says (without the release's own tests), then installed into D:\Software\<app>.
rem
rem   build-release.bat                   build .\release and install it
rem   build-release.bat --no-install      stop at .\release
rem   build-release.bat --target <dir>    install folder (default D:\Software\<app>)
rem   build-release.bat --jobs N          parallel Rust compilations (CARGO_BUILD_JOBS)
rem   build-release.bat --ci              accepted, and the same as without it
rem
rem The install copies .\release over the install folder, made if missing. What only the install holds (data,
rem mukade-data, webview ...) stays as it is; nothing is backed up. release\installer\ holds installers to hand out:
rem it is not installed. While a program of the install folder is running, it waits for it to close.
rem Errors always leave through a label: with setlocal on, "exit /b 1" inside a parenthesized block returns 0.

setlocal EnableExtensions
set "ROOT=%~dp0"
set "SELF=%~nx0"
cd /d "%ROOT%" || goto :fail
set "APP="
for /f "usebackq delims=" %%A in (`node .github\scripts\release.mjs config app`) do set "APP=%%A"
if not defined APP goto :fail
set "EXE="
for /f "usebackq delims=" %%E in (`node .github\scripts\release.mjs config exe`) do set "EXE=%%E"
set "INSTALL=D:\Software\%APP%"
set "DO_INSTALL=1"

:args
if "%~1"=="" goto :args_done
if /i "%~1"=="--no-install" (set "DO_INSTALL=0" & shift & goto :args)
if /i "%~1"=="--ci" (shift & goto :args)
if /i "%~1"=="--target" goto :arg_target
if /i "%~1"=="--jobs" goto :arg_jobs
goto :usage
:arg_target
if "%~2"=="" goto :usage
set "INSTALL=%~f2"
shift & shift & goto :args
:arg_jobs
if "%~2"=="" goto :usage
set "CARGO_BUILD_JOBS=%~2"
shift & shift & goto :args
:args_done
if "%INSTALL:~-1%"=="\" set "INSTALL=%INSTALL:~0,-1%"

node .github\scripts\build.mjs
if errorlevel 1 goto :fail
if not "%DO_INSTALL%"=="1" goto :done

echo Install into %INSTALL%
if not exist "%INSTALL%\" mkdir "%INSTALL%" || goto :fail
set "SHOWN="
:install_wait
set "RUNNING=0"
for /f "usebackq delims=" %%N in (`powershell -NoProfile -NonInteractive -Command "$d = [IO.Path]::GetFullPath('%INSTALL%') + '\'; @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($d, [StringComparison]::OrdinalIgnoreCase) }).Count"`) do set "RUNNING=%%N"
if "%RUNNING%"=="0" goto :install_copy
if not defined SHOWN echo     %APP% is running from %INSTALL%: close it, the install goes on by itself.
set "SHOWN=1"
ping -n 4 127.0.0.1 >nul
goto :install_wait
:install_copy
robocopy "%ROOT%release" "%INSTALL%" /E /XD "%ROOT%release\installer" /R:10 /W:2 /NFL /NDL /NJH /NP
if errorlevel 8 (echo [ERROR] copy into %INSTALL% failed: a file may still be in use. & goto :fail)
echo     installed  %INSTALL%\%EXE%

:done
call :pause_if_clicked
endlocal
exit /b 0

:pause_if_clicked
rem Started with a double-click from Explorer: keep the window open to read the result. Never in CI.
if defined CI exit /b 0
echo %CMDCMDLINE% | "%SystemRoot%\System32\find.exe" /i "%SELF%" >nul && pause
exit /b 0

:usage
echo [ERROR] invalid arguments: %*
echo Usage: %SELF% [--no-install] [--target ^<folder^>] [--jobs N]
call :pause_if_clicked
endlocal
exit /b 1

:fail
echo.
echo [ERROR] %APP% build-release stopped: read the error above.
call :pause_if_clicked
endlocal
exit /b 1
