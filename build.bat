@echo off
rem Builds dist\FarsiYar.zip and dist\FarsiYar-setup.exe for release. Needs Rust, Python (only for the list of licences)
rem and NSIS, on the PATH or where Tauri puts it.
title FarsiYar build
cd /d "%~dp0"
rem the C runtime goes into the exe: not every PC has vcruntime140.dll
set RUSTFLAGS=-C target-feature=+crt-static
cargo build --release || goto :fail
set OUT=target\package\FarsiYar
if exist target\package rmdir /s /q target\package
mkdir %OUT%\licenses dist 2>nul
copy /y target\release\farsiyar.exe %OUT%\FarsiYar.exe >nul || goto :fail
copy /y target\release\farsiyar-speech.exe %OUT%\ >nul || goto :fail
copy /y README.md %OUT%\ >nul || goto :fail
copy /y LICENSE %OUT%\ >nul || goto :fail
copy /y assets\fonts\OFL.txt %OUT%\licenses\Vazirmatn-OFL.txt >nul || goto :fail
copy /y vendor\gpui_platform_windows\LICENSE-APACHE %OUT%\licenses\GPUI-Apache-2.0.txt >nul || goto :fail
copy /y vendor\tinyasr\LICENSE %OUT%\licenses\farsiyar-speech-GPL-3.0.txt >nul || goto :fail
python tools\licenses.py %OUT%\licenses\Rust-packages.txt || goto :fail
powershell -NoProfile -Command "Compress-Archive -Force %OUT% dist\FarsiYar.zip" || goto :fail
set "PATH=%PATH%;%LOCALAPPDATA%\tauri\NSIS"
makensis /V2 setup\FarsiYar.nsi || goto :fail
echo.
echo Done: dist\FarsiYar.zip and dist\FarsiYar-setup.exe
if not defined CI pause
exit /b 0
:fail
echo.
echo Build failed.
if not defined CI pause
exit /b 1
