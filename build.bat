@echo off
setlocal

set SRC=main.cpp
set OUT=wm.exe

:: Check if MSVC cl.exe is already in PATH
where cl >nul 2>nul
if %ERRORLEVEL%==0 goto :build_msvc

:: Try to locate Visual Studio 2022 / 2026 Build Tools via vswhere
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
    for /f "usebackq tokens=*" %%i in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do (
        set "VSINSTALL=%%i"
    )
)

if not defined VSINSTALL (
    for %%D in (
        "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools"
        "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\Community"
        "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\Professional"
        "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\Enterprise"
        "%ProgramFiles%\Microsoft Visual Studio\2022\Community"
        "%ProgramFiles%\Microsoft Visual Studio\2022\Professional"
        "%ProgramFiles%\Microsoft Visual Studio\2022\Enterprise"
    ) do (
        if exist "%%~D\VC\Auxiliary\Build\vcvars64.bat" (
            set "VSINSTALL=%%~D"
            goto :found_vs
        )
    )
)

:found_vs
if defined VSINSTALL (
    if exist "%VSINSTALL%\VC\Auxiliary\Build\vcvars64.bat" (
        call "%VSINSTALL%\VC\Auxiliary\Build\vcvars64.bat" >nul
        goto :build_msvc
    )
)

:: Fallback to MinGW g++
where g++ >nul 2>nul
if %ERRORLEVEL%==0 goto :build_mingw

echo [ERROR] Neither MSVC (cl.exe) nor MinGW (g++.exe) was found.
echo Install Visual Studio Build Tools (C++ workload) or MinGW-w64.
exit /b 1

:build_msvc
echo [BUILD] Compiling %SRC% with MSVC...
cl /std:c++20 /EHsc /O2 /W3 /DUNICODE /D_UNICODE %SRC% /Fe:%OUT% user32.lib dwmapi.lib gdi32.lib gdiplus.lib shell32.lib /link /SUBSYSTEM:WINDOWS
if %ERRORLEVEL% NEQ 0 exit /b %ERRORLEVEL%
del *.obj 2>nul
echo [SUCCESS] Built %OUT%
exit /b 0

:build_mingw
echo [BUILD] Compiling %SRC% with MinGW g++...
g++ -std=c++20 -O2 -Wall -DUNICODE -D_UNICODE %SRC% -o %OUT% -luser32 -ldwmapi -lgdi32 -lgdiplus -lshell32 -mwindows
if %ERRORLEVEL% NEQ 0 exit /b %ERRORLEVEL%
echo [SUCCESS] Built %OUT%
exit /b 0