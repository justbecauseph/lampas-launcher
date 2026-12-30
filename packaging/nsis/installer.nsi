; Lampas Launcher NSIS One-Click Installer
!ifndef VERSION
  !define VERSION "1.18.0"
!endif
!ifndef EXE_SOURCE
  !define EXE_SOURCE "..\..\release\LampasLauncher-${VERSION}-Windows.exe"
!endif
!ifndef MUSIC_HELPER_SOURCE
  !define MUSIC_HELPER_SOURCE "..\..\target\release\lampas-music-audio.exe"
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
  ; A running launcher or music helper locks its exe; check both before deleting
  ; anything so an abort leaves the existing install intact.
  IfFileExists "$INSTDIR\Lampas Launcher.exe" 0 launcher_unlocked
  ClearErrors
  FileOpen $0 "$INSTDIR\Lampas Launcher.exe" a
  IfErrors 0 +2
  Abort "Lampas Launcher is running. Close it and run the installer again."
  FileClose $0
launcher_unlocked:

  IfFileExists "$INSTDIR\lampas-music-audio.exe" 0 helper_unlocked
  ClearErrors
  FileOpen $0 "$INSTDIR\lampas-music-audio.exe" a
  IfErrors 0 +2
  Abort "Lampas Music Audio is running. Close Minecraft and run the installer again."
  FileClose $0
helper_unlocked:

  IfFileExists "$INSTDIR\Lampas Launcher.exe" 0 +5
  ClearErrors
  Delete "$INSTDIR\Lampas Launcher.exe"
  IfErrors 0 +2
  Abort "Lampas Launcher is running. Close it and run the installer again."
  IfFileExists "$INSTDIR\lampas-music-audio.exe" 0 +5
  ClearErrors
  Delete "$INSTDIR\lampas-music-audio.exe"
  IfErrors 0 +2
  Abort "Lampas Music Audio is running. Close Minecraft and run the installer again."
  File "/oname=Lampas Launcher.exe" "${EXE_SOURCE}"
  File "/oname=lampas-music-audio.exe" "${MUSIC_HELPER_SOURCE}"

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
  ; Verify both binaries are unlocked before deleting anything or removing
  ; shortcuts and registry keys so an abort leaves the install consistent.
  IfFileExists "$INSTDIR\Lampas Launcher.exe" 0 un_launcher_unlocked
  ClearErrors
  FileOpen $0 "$INSTDIR\Lampas Launcher.exe" a
  IfErrors 0 +2
  Abort "Lampas Launcher is running. Close it and run the uninstaller again."
  FileClose $0
un_launcher_unlocked:

  IfFileExists "$INSTDIR\lampas-music-audio.exe" 0 un_helper_unlocked
  ClearErrors
  FileOpen $0 "$INSTDIR\lampas-music-audio.exe" a
  IfErrors 0 +2
  Abort "Lampas Music Audio is running. Close Minecraft and run the uninstaller again."
  FileClose $0
un_helper_unlocked:

  ClearErrors
  Delete "$INSTDIR\Lampas Launcher.exe"
  IfErrors 0 +2
  Abort "Lampas Launcher is running. Close it and run the uninstaller again."

  IfFileExists "$INSTDIR\lampas-music-audio.exe" 0 +5
  ClearErrors
  Delete "$INSTDIR\lampas-music-audio.exe"
  IfErrors 0 +2
  Abort "Lampas Music Audio is running. Close Minecraft and run the uninstaller again."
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
