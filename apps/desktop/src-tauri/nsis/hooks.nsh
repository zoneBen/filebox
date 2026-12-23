; FileBox NSIS installer hooks (per-user install).
; - Registers the Tauri desktop shell for login autostart under HKCU Run.
; - Offers to install the bundled official Dokan2 driver (required only for
;   virtual drive mounting) with a UAC elevation prompt. The driver can also be
;   installed later from the FileBox Mount tab.
!include "LogicLib.nsh"

!define FILEBOX_DOKAN_MSI_NAME "Dokan_x64.msi"

; Returns without doing anything when Dokan2 is already installed, the MSI is
; missing, or the user declines the prompt. Installs silently after the prompt
; (or in silent installs, defaulting to Yes via /SD IDYES).
Function FileBoxEnsureDokanDriver
  ${If} ${RunningX64}
    ${If} ${FileExists} "$WINDIR\Sysnative\drivers\dokan2.sys"
    ${AndIf} ${FileExists} "$WINDIR\Sysnative\dokan2.dll"
      Return
    ${EndIf}
  ${Else}
    ${If} ${FileExists} "$WINDIR\System32\drivers\dokan2.sys"
    ${AndIf} ${FileExists} "$WINDIR\System32\dokan2.dll"
      Return
    ${EndIf}
  ${EndIf}

  ${IfNot} ${FileExists} "$INSTDIR\dokan\${FILEBOX_DOKAN_MSI_NAME}"
    Return
  ${EndIf}

  MessageBox MB_YESNO|MB_ICONQUESTION "安装虚拟磁盘挂载需要 Dokan2 驱动（Dokany 官方驱动，需要管理员权限）。$\r$\n$\r$\nInstall the bundled Dokan2 mount driver now?$\r$\nAdministrator approval (UAC) is required. You can also install it later from the FileBox Mount tab." /SD IDYES IDYES filebox_dokan_install
  Return

filebox_dokan_install:
  ; Pass paths through environment variables so spaces or quotes in the
  ; per-user install path or username cannot break PowerShell quoting.
  System::Call 'kernel32::SetEnvironmentVariable(t "FILEBOX_DOKAN_MSI", t "$INSTDIR\dokan\${FILEBOX_DOKAN_MSI_NAME}")'
  System::Call 'kernel32::SetEnvironmentVariable(t "FILEBOX_DOKAN_LOG", t "$TEMP\filebox-dokan-install.log")'
  ExecWait `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -Command "$$ErrorActionPreference = 'Stop'; $$q = [char]34; $$msi = $$env:FILEBOX_DOKAN_MSI; $$log = $$env:FILEBOX_DOKAN_LOG; $$arg = '/i ' + $$q + $$msi + $$q + ' /qn /norestart /L*v ' + $$q + $$log + $$q; $$p = Start-Process -FilePath 'msiexec.exe' -Verb RunAs -Wait -PassThru -ArgumentList $$arg; exit $$p.ExitCode"` $0

  ${If} $0 == 0
    ; Installed (driver may load immediately; verify files are in place).
    ${If} ${FileExists} "$WINDIR\Sysnative\drivers\dokan2.sys"
    ${OrIf} ${FileExists} "$WINDIR\System32\drivers\dokan2.sys"
      ; Driver files are present; no restart notice needed.
      Nop
    ${Else}
      MessageBox MB_OK|MB_ICONINFORMATION "Dokan2 驱动安装程序已结束，请重启 Windows 后生效。$\r$\nDokan2 driver setup finished. Restart Windows if mounting is not available yet."
    ${EndIf}
  ${ElseIf} $0 == 3010
    MessageBox MB_OK|MB_ICONINFORMATION "Dokan2 驱动已安装，需要重启 Windows 后生效。$\r$\nDokan2 driver installed. Restart Windows to activate the drive."
  ${ElseIf} $0 == 1641
    MessageBox MB_OK|MB_ICONINFORMATION "Dokan2 驱动已安装，需要重启 Windows 后生效。$\r$\nDokan2 driver installed. Restart Windows to activate the drive."
  ${Else}
    MessageBox MB_OK|MB_ICONEXCLAMATION "Dokan2 驱动安装未完成（退出码 $0）。$\r$\n你仍可使用保险箱与云同步；稍后可在 FileBox 的「挂载」页点击「安装 Dokan2 驱动」重试。$\r$\n$\r$\nDokan2 driver installation did not complete (code $0). You can retry later from the Mount tab in FileBox."
  ${EndIf}
FunctionEnd

; Stop the tray shell and daemon before updating or uninstalling so
; fileboxd.exe / the desktop binary are not locked when NSIS deletes or
; replaces them. The GUI is stopped first to keep its bridge from respawning
; the daemon; then fileboxctl asks fileboxd to shut down gracefully
; (unmounting vaults and flushing state), with taskkill as a fallback for
; stale/older daemons. Implemented as a macro (not a Function) so it is only
; expanded inside install/uninstall sections after Tauri defines are available.
!macro FileBoxStopRunningProcesses
  nsExec::ExecToLog /TIMEOUT=15000 '"$SYSDIR\taskkill.exe" /IM "${MAINBINARYNAME}.exe" /F'
  Pop $0
  nsExec::ExecToLog /TIMEOUT=15000 '"$SYSDIR\taskkill.exe" /IM "FileBox.exe" /F'
  Pop $0

  ${If} ${FileExists} "$INSTDIR\fileboxctl.exe"
    nsExec::ExecToLog /TIMEOUT=5000 '"$INSTDIR\fileboxctl.exe" --no-auto-start daemon stop'
    Pop $0
    Sleep 2000
  ${EndIf}

  nsExec::ExecToLog /TIMEOUT=15000 '"$SYSDIR\taskkill.exe" /IM "fileboxd.exe" /F'
  Pop $0
  Sleep 500
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro FileBoxStopRunningProcesses
!macroend

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FileBox" '"$INSTDIR\${MAINBINARYNAME}.exe"'
  Call FileBoxEnsureDokanDriver
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro FileBoxStopRunningProcesses
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FileBox"
!macroend
