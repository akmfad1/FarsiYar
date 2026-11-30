@echo off
rem Builds dist\FarsiYar\FarsiYar.exe and dist\FarsiYar.zip for release.
title FarsiYar build
cd /d "%~dp0"
python -m pip install -q -r requirements.txt pyinstaller || goto :fail
rem the exe icon, drawn by the app itself
python -c "from PySide6.QtWidgets import QApplication; a = QApplication([]); from app.ui.widgets import app_icon; app_icon().pixmap(256).save('app.ico')" || goto :fail
python -m PyInstaller --noconfirm --clean --windowed --name FarsiYar --icon app.ico ^
    --add-data "data;data" --add-data "app\ui\style.qss;app\ui" main.py || goto :fail
copy /y README.md dist\FarsiYar\ >nul
copy /y LICENSE dist\FarsiYar\ >nul
powershell -NoProfile -Command "Compress-Archive -Force dist\FarsiYar dist\FarsiYar.zip" || goto :fail
echo.
echo Done: dist\FarsiYar.zip
pause
exit /b 0
:fail
echo.
echo Build failed.
pause
exit /b 1
