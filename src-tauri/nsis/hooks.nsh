; FineDesk NSIS Installer Lifecycle Hooks
; - Pre-install: stop any running FineDeskService so upgrades never hit file-in-use locks.
; - Post-install: register & start Session 0 FineDeskService automatically so lock-screen
;   unattended guard works out of the box without manual setup in Advanced Settings.
; - Pre-uninstall: cleanly stop and remove FineDeskService (zero residue).

!macro NSIS_HOOK_PREINSTALL
  nsExec::ExecToStack 'net.exe stop FineDeskService'
  Pop $0
  Pop $1
  Sleep 800
!macroend

!macro NSIS_HOOK_POSTINSTALL
  nsExec::ExecToStack '"$INSTDIR\finedesk-app.exe" --install-service-silent'
  Pop $0
  Pop $1
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToStack '"$INSTDIR\finedesk-app.exe" --uninstall-service-silent'
  Pop $0
  Pop $1
  Sleep 500
!macroend
