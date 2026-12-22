; FileBox NSIS installer hooks (per-user install).
; Registers the Tauri desktop shell for login autostart under HKCU Run.
!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FileBox" '"$INSTDIR\FileBox.exe"'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "FileBox"
!macroend
