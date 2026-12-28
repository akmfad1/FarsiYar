; Installer: build.bat runs makensis setup\FarsiYar.nsi after target\package is made. Writes dist\FarsiYar-setup.exe.
; For this user only and without an administrator, because the settings are next to the program.
Unicode true
ManifestDPIAware true
!include MUI2.nsh
!include Sections.nsh
!searchparse /file ..\Cargo.toml 'version = "' VERSION '"'
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\FarsiYar"
!define AUTOSTART $SMSTARTUP\FarsiYar.lnk ; the same link as in src/win.rs

Name "فارسی‌یار ${VERSION}"
OutFile ..\dist\FarsiYar-setup.exe
InstallDir $LOCALAPPDATA\Programs\FarsiYar
InstallDirRegKey HKCU "${UNINSTALL}" InstallLocation
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText " "
SpaceTexts none

!define MUI_ICON ..\assets\app.ico
!define MUI_UNICON ..\assets\app.ico
!define MUI_WELCOMEFINISHPAGE_BITMAP side.bmp
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_FINISHPAGE_RUN $INSTDIR\FarsiYar.exe
!define MUI_PAGE_CUSTOMFUNCTION_SHOW MirrorChecks
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.MirrorChecks
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE Farsi
SetFont /LANG=${LANG_FARSI} FarsiYarSetup 8

; Vazirmatn with shorter lines (tools/setup_font.py), for the windows of this process only; nothing is installed.
!macro LOAD_FONT
  InitPluginsDir
  File /oname=$PLUGINSDIR\regular.ttf regular.ttf
  File /oname=$PLUGINSDIR\bold.ttf bold.ttf
  System::Call 'gdi32::AddFontResourceExW(w "$PLUGINSDIR\regular.ttf", i 0x10, p 0)' ; FR_PRIVATE
  System::Call 'gdi32::AddFontResourceExW(w "$PLUGINSDIR\bold.ttf", i 0x10, p 0)'
!macroend

; Ends the program in $INSTDIR, or its files cannot be replaced. The folder goes in a variable, for names with a quote.
; sysnative: this installer is 32-bit, and a 32-bit PowerShell does not see the path of a 64-bit program.
!macro CLOSE_PROGRAM
  System::Call 'kernel32::SetEnvironmentVariable(t "FARSIYAR_DIR", t "$INSTDIR\")'
  nsExec::ExecToLog `$WINDIR\sysnative\WindowsPowerShell\v1.0\powershell.exe -NoProfile -Command "$$p = Get-Process FarsiYar, farsiyar-speech -ErrorAction Ignore | Where-Object { $$_.Path -and $$_.Path.StartsWith($$env:FARSIYAR_DIR, 'OrdinalIgnoreCase') }; if ($$p) { $$p | Stop-Process -Force; $$p | Wait-Process -Timeout 10 }"`
  Pop $0
!macroend

Section "فارسی‌یار" MAIN
  SectionIn RO
  !insertmacro CLOSE_PROGRAM
  SetOutPath $INSTDIR
  File /r ..\target\package\FarsiYar\*
  WriteUninstaller $INSTDIR\uninstall.exe
  CreateShortcut $SMPROGRAMS\FarsiYar.lnk $INSTDIR\FarsiYar.exe
  WriteRegStr HKCU "${UNINSTALL}" DisplayName "فارسی‌یار (FarsiYar)"
  WriteRegStr HKCU "${UNINSTALL}" DisplayVersion ${VERSION}
  WriteRegStr HKCU "${UNINSTALL}" DisplayIcon $INSTDIR\FarsiYar.exe
  WriteRegStr HKCU "${UNINSTALL}" InstallLocation $INSTDIR
  WriteRegStr HKCU "${UNINSTALL}" UninstallString '"$INSTDIR\uninstall.exe"'
  Delete "${AUTOSTART}"
SectionEnd

Section "اجرا با روشن شدن ویندوز" WITH_WINDOWS
  CreateShortcut "${AUTOSTART}" $INSTDIR\FarsiYar.exe
SectionEnd

; An update keeps the choice that was made before.
Function .onInit
  !insertmacro LOAD_FONT
  ${If} ${FileExists} $INSTDIR\FarsiYar.exe
  ${AndIfNot} ${FileExists} "${AUTOSTART}"
    !insertmacro UnselectSection ${WITH_WINDOWS}
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro LOAD_FONT
FunctionEnd

; Windows mirrors the whole list in Persian, the check marks too; pictures that are mirrored already come out right.
!macro MIRROR_CHECKS un
Function ${un}MirrorChecks
  InitPluginsDir
  File /oname=$PLUGINSDIR\checks.bmp checks-rtl.bmp
  System::Call 'comctl32::ImageList_LoadImageW(p 0, w "$PLUGINSDIR\checks.bmp", i 16, i 0, i 0xFF00FF, i 0, i 0x10) p .r0'
  FindWindow $1 "#32770" "" $HWNDPARENT
  GetDlgItem $1 $1 1032
  SendMessage $1 0x1109 2 $0 ; TVM_SETIMAGELIST, TVSIL_STATE
FunctionEnd
!macroend
!insertmacro MIRROR_CHECKS ""
!insertmacro MIRROR_CHECKS "un."

Section "un.برنامه و مدل گفتار" UN_MAIN
  SectionIn RO
  !insertmacro CLOSE_PROGRAM
  Delete $INSTDIR\FarsiYar.exe
  Delete $INSTDIR\farsiyar-speech.exe
  Delete $INSTDIR\README.md
  Delete $INSTDIR\LICENSE
  Delete $INSTDIR\uninstall.exe
  RMDir /r $INSTDIR\licenses
  RMDir /r $INSTDIR\models
  Delete $SMPROGRAMS\FarsiYar.lnk
  Delete "${AUTOSTART}"
  DeleteRegKey HKCU "${UNINSTALL}"
  RMDir $INSTDIR
SectionEnd

Section /o "un.تنظیمات، کلید API و تاریخچه" UN_DATA
  Delete $INSTDIR\config.json
  Delete $INSTDIR\history.json
  Delete $INSTDIR\translations.json
  RMDir $INSTDIR
SectionEnd

LangString ABOUT_MAIN ${LANG_FARSI} "خود برنامه. تنظیمات و تاریخچه نسخه قبلی می‌ماند."
LangString ABOUT_WINDOWS ${LANG_FARSI} "بعداً هم در صفحه «عمومی» برنامه می‌شود عوضش کرد."
LangString ABOUT_UN_MAIN ${LANG_FARSI} "برنامه، میانبرها و مدل دانلودشده پاک می‌شوند."
LangString ABOUT_UN_DATA ${LANG_FARSI} "اگر دوباره نصب می‌کنید، این را انتخاب نکنید."
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${MAIN} $(ABOUT_MAIN)
  !insertmacro MUI_DESCRIPTION_TEXT ${WITH_WINDOWS} $(ABOUT_WINDOWS)
!insertmacro MUI_FUNCTION_DESCRIPTION_END
!insertmacro MUI_UNFUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${UN_MAIN} $(ABOUT_UN_MAIN)
  !insertmacro MUI_DESCRIPTION_TEXT ${UN_DATA} $(ABOUT_UN_DATA)
!insertmacro MUI_UNFUNCTION_DESCRIPTION_END
