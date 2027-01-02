; The installer. Run by build.sh, which puts the files together.
; It installs for one user, and so needs no administrator.

Unicode true
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "LogicLib.nsh"

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Walltone"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"

Name "Walltone"
OutFile "${OUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Walltone"
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
ManifestDPIAware true

!define MUI_ICON "..\..\walltone-app\assets\icon.ico"
!define MUI_UNICON "..\..\walltone-app\assets\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\walltone-app.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Files of running programs can not be replaced.
!macro StopPrograms
  ${If} ${FileExists} "$INSTDIR\walltone-runtime.exe"
    nsExec::Exec '"$INSTDIR\walltone-runtime.exe" stop'
    Pop $0
  ${EndIf}
  nsExec::Exec 'taskkill /F /IM walltone-app.exe'
  Pop $0
  nsExec::Exec 'taskkill /F /IM walltone-runtime.exe'
  Pop $0
  Sleep 500
!macroend

; One by one, because people can choose a folder that has other things in it.
!macro DeletePrograms
  Delete "$INSTDIR\walltone-app.exe"
  Delete "$INSTDIR\walltone-runtime.exe"
  Delete "$INSTDIR\avcodec-*.dll"
  Delete "$INSTDIR\avformat-*.dll"
  Delete "$INSTDIR\avutil-*.dll"
  Delete "$INSTDIR\swresample-*.dll"
  Delete "$INSTDIR\swscale-*.dll"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\LICENSE.Lumenwall.txt"
  Delete "$INSTDIR\LICENSE.FFmpeg.txt"
!macroend

Section "Walltone"
  !insertmacro StopPrograms
  !insertmacro DeletePrograms
  SetOutPath "$INSTDIR"
  File "${STAGE}\*"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Walltone.lnk" "$INSTDIR\walltone-app.exe"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Walltone"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\walltone-app.exe"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Kasper24"
  WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "https://github.com/Kasper24/walltone"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

; Settings and downloaded wallpapers stay.
Section "Uninstall"
  !insertmacro StopPrograms
  !insertmacro DeletePrograms
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Walltone.lnk"
  ; "Bring the wallpaper back when I log in"
  DeleteRegValue HKCU "${RUN}" "Walltone"
  DeleteRegKey HKCU "${UNINSTALL}"
SectionEnd
