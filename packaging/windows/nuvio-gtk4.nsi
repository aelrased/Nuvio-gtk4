; Nuvio GTK4 - Windows x64 installer (NSIS 3, Unicode). Built by
; apps\nuvio-gtk4\scripts\build-windows-package.ps1, which passes:
;   /DVERSION=<x.y.z> /DSRCDIR=<portable folder: bin\, lib\, share\, etc\, nuvio-astra.ico> /DOUTFILE=<setup.exe>
;
; Per-user install (no administrator rights): %LOCALAPPDATA%\Programs\Nuvio GTK4, Start menu and
; desktop shortcuts, entry in "Apps & features". User data stays in %APPDATA%\NuvioNextGen (or the
; GTK4 data folder) and is never touched by install or uninstall.

Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"

!define APPNAME "Nuvio GTK4"
!define EXENAME "Nuvio GTK4.exe"
!define UNINSTNAME "Uninstall Nuvio GTK4.exe"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\NuvioGTK4"

Name "${APPNAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Nuvio GTK4"
InstallDirRegKey HKCU "Software\NuvioGTK4" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "${APPNAME} ${VERSION}"

!define MUI_ICON "${SRCDIR}\nuvio-astra.ico"
!define MUI_UNICON "${SRCDIR}\nuvio-astra.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXENAME}"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Arabic"
!insertmacro MUI_LANGUAGE "PortugueseBR"
!insertmacro MUI_LANGUAGE "Spanish"
!insertmacro MUI_LANGUAGE "French"
!insertmacro MUI_LANGUAGE "German"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "${APPNAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "${APPNAME} Setup"
VIAddVersionKey /LANG=${LANG_ENGLISH} "CompanyName" "${APPNAME}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "GPL-3.0"

Section "${APPNAME}" Main
  SetOutPath "$INSTDIR"
  ; Replace the previous files in place (an old running copy is closed by the user first).
  RMDir /r "$INSTDIR\bin"
  RMDir /r "$INSTDIR\lib"
  RMDir /r "$INSTDIR\share"
  RMDir /r "$INSTDIR\etc"
  File /r "${SRCDIR}\*.*"
  WriteUninstaller "$INSTDIR\${UNINSTNAME}"

  CreateShortcut "$SMPROGRAMS\${APPNAME}.lnk" "$INSTDIR\${EXENAME}" "" "$INSTDIR\Nuvio GTK4.exe" 0
  CreateShortcut "$DESKTOP\${APPNAME}.lnk" "$INSTDIR\${EXENAME}" "" "$INSTDIR\Nuvio GTK4.exe" 0

  WriteRegStr HKCU "Software\NuvioGTK4" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" "$INSTDIR\Nuvio GTK4.exe,0"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${APPNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\${UNINSTNAME}"'
  WriteRegStr HKCU "${UNINSTKEY}" "QuietUninstallString" '"$INSTDIR\${UNINSTNAME}" /S'
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  ; Program files only. User data is kept.
  Delete "$INSTDIR\${EXENAME}"
  Delete "$INSTDIR\Nuvio GTK4.exe"
  RMDir /r "$INSTDIR\bin"
  RMDir /r "$INSTDIR\lib"
  RMDir /r "$INSTDIR\share"
  RMDir /r "$INSTDIR\etc"
  Delete "$INSTDIR\nuvio-astra.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\${UNINSTNAME}"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APPNAME}.lnk"
  Delete "$DESKTOP\${APPNAME}.lnk"
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "Software\NuvioGTK4"
SectionEnd
