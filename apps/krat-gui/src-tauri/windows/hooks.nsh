!macro NSIS_HOOK_POSTINSTALL
  ; Windows Explorer context menu entries for the current user.
  WriteRegStr HKCU "Software\Classes\*\shell\KratZip" "" "Compress with Krat (.zip)"
  WriteRegStr HKCU "Software\Classes\*\shell\KratZip" "Icon" "$INSTDIR\krat-gui.exe,0"
  WriteRegStr HKCU "Software\Classes\*\shell\KratZip\command" "" '"$INSTDIR\krat-gui.exe" --compress zip "%1"'
  WriteRegStr HKCU "Software\Classes\*\shell\KratZpaq" "" "Compress with Krat (.zpaq)"
  WriteRegStr HKCU "Software\Classes\*\shell\KratZpaq" "Icon" "$INSTDIR\krat-gui.exe,0"
  WriteRegStr HKCU "Software\Classes\*\shell\KratZpaq\command" "" '"$INSTDIR\krat-gui.exe" --compress zpaq "%1"'
  WriteRegStr HKCU "Software\Classes\Directory\shell\KratZip" "" "Compress with Krat (.zip)"
  WriteRegStr HKCU "Software\Classes\Directory\shell\KratZip" "Icon" "$INSTDIR\krat-gui.exe,0"
  WriteRegStr HKCU "Software\Classes\Directory\shell\KratZip\command" "" '"$INSTDIR\krat-gui.exe" --compress zip "%1"'
  WriteRegStr HKCU "Software\Classes\Directory\shell\KratZpaq" "" "Compress with Krat (.zpaq)"
  WriteRegStr HKCU "Software\Classes\Directory\shell\KratZpaq" "Icon" "$INSTDIR\krat-gui.exe,0"
  WriteRegStr HKCU "Software\Classes\Directory\shell\KratZpaq\command" "" '"$INSTDIR\krat-gui.exe" --compress zpaq "%1"'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\*\shell\KratZip"
  DeleteRegKey HKCU "Software\Classes\*\shell\KratZpaq"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\KratZip"
  DeleteRegKey HKCU "Software\Classes\Directory\shell\KratZpaq"
!macroend
