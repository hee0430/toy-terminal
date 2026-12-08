; ToyTerm 설치 파일 (NSIS). 빌드: installer\build.ps1
; 기존 Tauri 설치 파일과 같은 규칙: 현재 사용자 설치(관리자 권한 불필요), 기본 위치 %LOCALAPPDATA%\ToyTerm,
; 이미 설치돼 있으면(HKCU\Software\toy\ToyTerm) 그 위치에 다시 설치한다. 앱은 데이터(profiles.json 등)를
; exe 옆에 두므로 같은 위치에 덮어 설치하면 데이터가 이어진다. 지울 때도 데이터 파일은 남긴다.
; /P(기존 앱의 자동 업데이트)나 /S로 실행하면 화면 없이 설치하고, 끝나면 앱을 다시 실행한다.
Unicode true
!include "MUI2.nsh"
!include "FileFunc.nsh"
!insertmacro GetOptions

!ifndef VERSION
  !define VERSION "0.0.0"
!endif
!ifndef EXE
  !error "EXE(설치할 exe 경로)를 /DEXE=... 로 넘겨 주세요"
!endif
!ifndef OUTFILE
  !define OUTFILE "ToyTerm_${VERSION}_x64-setup.exe"
!endif

Name "ToyTerm"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\ToyTerm"
InstallDirRegKey HKCU "Software\toy\ToyTerm" ""
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\ToyTerm.exe"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "Korean"
!insertmacro MUI_LANGUAGE "English"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "ToyTerm"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "ToyTerm 설치"
VIAddVersionKey "LegalCopyright" "Copyright (c) 2026 hee0430"

; 앱이 켜져 있으면(자동 업데이트로 실행된 경우 앱이 곧 끝난다) 파일이 풀릴 때까지 최대 20초 기다린다
Function .onInit
  ; 기존 앱의 자동 업데이트는 /P(화면 없이 진행 표시만)로 실행한다. 여기서는 화면 없이 설치한다.
  ${GetOptions} $CMDLINE "/P" $R0
  IfErrors 0 quiet
  ClearErrors
  ${GetOptions} $CMDLINE "/UPDATE" $R0
  IfErrors 0 quiet
  ClearErrors
  Goto go
  quiet:
  SetSilent silent
  go:
  StrCpy $0 0
  wait:
  IfFileExists "$INSTDIR\ToyTerm.exe" 0 done
  ClearErrors
  FileOpen $1 "$INSTDIR\ToyTerm.exe" a
  IfErrors 0 free
  IntOp $0 $0 + 1
  IntCmp $0 40 done 0 done
  Sleep 500
  Goto wait
  free:
  FileClose $1
  done:
FunctionEnd

; 조용한 설치(자동 업데이트)가 끝나면 앱을 다시 실행한다
Function .onInstSuccess
  IfSilent run 0
  ${GetOptions} $CMDLINE "/R" $R0
  IfErrors skip run
  run:
  Exec '"$INSTDIR\ToyTerm.exe"'
  skip:
FunctionEnd

Section "ToyTerm"
  SetOutPath "$INSTDIR"
  File "/oname=ToyTerm.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\ToyTerm.lnk" "$INSTDIR\ToyTerm.exe"
  CreateShortcut "$DESKTOP\ToyTerm.lnk" "$INSTDIR\ToyTerm.exe"

  WriteRegStr HKCU "Software\toy\ToyTerm" "" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "DisplayName" "ToyTerm"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "Publisher" "toy"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "DisplayIcon" "$INSTDIR\ToyTerm.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\ToyTerm.exe"
  Delete "$INSTDIR\uninstall.exe"
  Delete "$SMPROGRAMS\ToyTerm.lnk"
  Delete "$DESKTOP\ToyTerm.lnk"
  ; 프로필·설정 등 사용자 데이터는 남긴다. 폴더가 비었을 때만 지워진다.
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ToyTerm"
  DeleteRegKey HKCU "Software\toy\ToyTerm"
  DeleteRegKey /ifempty HKCU "Software\toy"
SectionEnd
