; Lampas Launcher NSIS One-Click Installer
!ifndef VERSION
  !define VERSION "1.16.2"
!endif
!ifndef EXE_SOURCE
  !define EXE_SOURCE "..\..\release\LampasLauncher-${VERSION}-Windows.exe"
!endif
!ifndef LICENSE_SOURCE
  !define LICENSE_SOURCE "..\..\release\licenses\fonts-LICENSE.txt"
!endif
!ifndef OUT_FILE
  !define OUT_FILE "..\..\release\LampasLauncher-Setup-${VERSION}.exe"
!endif

!define MUI_ICON "..\..\assets\lampas.ico"
!define MUI_UNICON "..\..\assets\lampas.ico"
!include "MUI2.nsh"

Name "Lampas Launcher"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\Lampas Launcher"
RequestExecutionLevel user
SetCompressor /SOLID lzma
SilentInstall silent

!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Hardening: restrict DLL search to System32 only (LOAD_LIBRARY_SEARCH_SYSTEM32 = 0x800)
; so a planted DLL next to the installer (e.g. in Downloads) is never loaded.
; Requires NSIS 3.x (System plug-in); runs per-user, no elevation.
Function .onInit
  System::Call 'kernel32::SetDefaultDllDirectories(i 0x00000800)'
FunctionEnd

Function un.onInit
  System::Call 'kernel32::SetDefaultDllDirectories(i 0x00000800)'
FunctionEnd

Section "Install"
  SetOutPath "$INSTDIR"
  ; A running launcher locks its exe; fail clearly instead of a half-updated install.
  IfFileExists "$INSTDIR\Lampas Launcher.exe" 0 +5
  ClearErrors
  Delete "$INSTDIR\Lampas Launcher.exe"
  IfErrors 0 +2
  Abort "Lampas Launcher is running. Close it and run the installer again."
  File "/oname=Lampas Launcher.exe" "${EXE_SOURCE}"

  SetOutPath "$INSTDIR\resources\licenses"
  File "/oname=fonts-LICENSE.txt" "${LICENSE_SOURCE}"

  WriteUninstaller "$INSTDIR\Uninstall Lampas Launcher.exe"

  CreateShortCut "$DESKTOP\Lampas Launcher.lnk" "$INSTDIR\Lampas Launcher.exe"
  CreateDirectory "$SMPROGRAMS\Lampas Launcher"
  CreateShortCut "$SMPROGRAMS\Lampas Launcher\Lampas Launcher.lnk" "$INSTDIR\Lampas Launcher.exe"
  CreateShortCut "$SMPROGRAMS\Lampas Launcher\Uninstall Lampas Launcher.lnk" "$INSTDIR\Uninstall Lampas Launcher.exe"

  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher" "DisplayName" "Lampas Launcher"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher" "Publisher" "Lampas Tech Team"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher" "DisplayIcon" '"$INSTDIR\Lampas Launcher.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher" "NoRepair" 1
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher" "UninstallString" '"$INSTDIR\Uninstall Lampas Launcher.exe"'
SectionEnd

Section "Uninstall"
  ; Remove the binary first: if it is locked (launcher running), abort before
  ; removing shortcuts and registry keys so the install stays consistent.
  ClearErrors
  Delete "$INSTDIR\Lampas Launcher.exe"
  IfErrors 0 +2
  Abort "Lampas Launcher is running. Close it and run the uninstaller again."

  Delete "$DESKTOP\Lampas Launcher.lnk"
  Delete "$SMPROGRAMS\Lampas Launcher\Lampas Launcher.lnk"
  Delete "$SMPROGRAMS\Lampas Launcher\Uninstall Lampas Launcher.lnk"
  RMDir "$SMPROGRAMS\Lampas Launcher"

  Delete "$INSTDIR\resources\licenses\fonts-LICENSE.txt"
  RMDir "$INSTDIR\resources\licenses"
  RMDir "$INSTDIR\resources"
  Delete "$INSTDIR\Uninstall Lampas Launcher.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\LampasLauncher"
SectionEnd
