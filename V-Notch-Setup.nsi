; V-Notch-Setup.nsi
; Bootstrapper for the native V-Notch setup experience
; AV-friendly: includes version info, visible UI, user-level install
; Pure-native self-contained installer (zero .NET runtime dependency)

!define APP_NAME "V-Notch"
!define APP_PUBLISHER "w0otdev"
!define APP_EXE "V-Notch.exe"
!define APP_BUILD_DIR "release"
!define APP_URL "https://github.com/w0otdev/V-Notch"

; Passed from rust/Cargo.toml by scripts/b.ps1.
!ifndef APP_VERSION_FULL
  !error "APP_VERSION_FULL must be supplied by scripts/b.ps1"
!endif
!ifndef APP_VERSION
  !define APP_VERSION "${APP_VERSION_FULL}"
!endif

!include "LogicLib.nsh"
!include "FileFunc.nsh"

Var UpdateArguments
Var WizardRunning

; ── Version Info (critical for AV trust) ───────────────────
VIProductVersion "${APP_VERSION_FULL}"
VIFileVersion "${APP_VERSION_FULL}"
VIAddVersionKey "ProductName"      "${APP_NAME}"
VIAddVersionKey "CompanyName"      "${APP_PUBLISHER}"
VIAddVersionKey "LegalCopyright"   "Copyright © 2026 ${APP_PUBLISHER}"
VIAddVersionKey "FileDescription"  "${APP_NAME} Installer"
VIAddVersionKey "FileVersion"      "${APP_VERSION_FULL}"
VIAddVersionKey "ProductVersion"   "${APP_VERSION}"
VIAddVersionKey "OriginalFilename" "V-Notch-Setup.exe"
VIAddVersionKey "InternalName"     "V-Notch-Setup"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "installers\V-Notch-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
RequestExecutionLevel user
!ifdef PACKED_PAYLOAD
    SetCompressor zlib
!else
    SetCompressor /SOLID lzma
    SetCompressorDictSize 96
!endif

; Keep extraction visible: a large payload can take several seconds before the
; native setup wizard starts, especially during updates or on slower disks/AV scanners.
SilentInstall normal
Page instfiles
ShowInstDetails nevershow
AutoCloseWindow true

Icon "Assets\icons\logo.ico"

Function .onUserAbort
    ; Extraction failures must remain dismissible. Protect staging only while
    ; the native setup wizard is actually using it; that wizard owns cancellation.
    ${If} $WizardRunning == 1
        Abort
    ${EndIf}
FunctionEnd

Section "Install"
    ; Extract the real app payload to a temp staging folder first. During auto-update,
    ; the installed V-Notch.exe is still running and locked, so writing directly to
    ; $INSTDIR here can make the bootstrapper fail before the native setup opens.
    InitPluginsDir
    !ifdef PACKED_PAYLOAD
    SetOutPath "$PLUGINSDIR"
    SetCompress off
    File /oname=extract-payload.exe "${PACKED_PAYLOAD}"
    SetCompress auto
    DetailPrint "Extracting V-Notch..."
    nsExec::Exec '"$PLUGINSDIR\extract-payload.exe" -y "-o$PLUGINSDIR\payload"'
    Pop $0
    Delete "$PLUGINSDIR\extract-payload.exe"
    ${If} $0 != "0"
        SetErrorLevel 1
        MessageBox MB_OK|MB_ICONSTOP "Could not extract the V-Notch installation files."
        Abort
    ${EndIf}
    SetOutPath "$PLUGINSDIR\payload"
    !else
    SetOutPath "$PLUGINSDIR\payload"
    ; Keep the smaller uninstaller before the larger application binary within
    ; the solid compression window.
    File "${APP_BUILD_DIR}\uninstall.exe"
    File "${APP_BUILD_DIR}\${APP_EXE}"
    File /r /x "uninstall.exe" /x "${APP_EXE}" "${APP_BUILD_DIR}\*"
    !endif

    ; Launch the native setup experience from the staged payload. The native setup is
    ; responsible for closing running instances and copying files into $INSTDIR.
    ; Forward only the explicit update switch, never arbitrary bootstrapper arguments.
    StrCpy $UpdateArguments ""
    ${GetParameters} $R0
    ClearErrors
    ${GetOptions} $R0 "--update" $R1
    ${Unless} ${Errors}
        StrCpy $UpdateArguments "--update"
    ${EndUnless}
    StrCpy $WizardRunning 1
    GetDlgItem $2 $HWNDPARENT 2
    EnableWindow $2 0
    HideWindow
    SetOutPath "$PLUGINSDIR"
    ExecWait '"$PLUGINSDIR\payload\${APP_EXE}" --setup --setup-source "$PLUGINSDIR\payload" --installer-path "$EXEPATH" $UpdateArguments' $0
    StrCpy $WizardRunning 0
    EnableWindow $2 1
    SetErrorLevel $0
SectionEnd

; Legacy uninstall commands are registry data and must never execute in this bootstrapper.
; Users can remove old Inno installations through Windows Settings.
