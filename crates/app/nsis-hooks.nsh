; Uninstall cleanup only. The installer never writes these keys — registry
; writes are owned by the application-side Windows module (#120 / #125).
!macro NSIS_HOOK_PREUNINSTALL
  DeleteRegKey HKCU "Software\Classes\rstxt"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\rsTxtSearcher"
  DeleteRegKey HKCU "Software\Classes\Directory\Background\shell\rsTxtSearcher"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "rsTxtSearcher"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "rsTxtSearcher"
!macroend
