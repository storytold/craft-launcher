Unicode true
!include "MUI2.nsh"
Name "ArtCraft Windows Integrator"
OutFile "..\..\dist\ArtCraftIntegrator-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\ArtCraftIntegrator"
RequestExecutionLevel user
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
Section
  SetOutPath "$INSTDIR"
  File "..\..\target\release\artcraft-windows-integrator.exe"
  File "..\..\assets\templates\blank.docx"
  File "..\..\assets\templates\blank.xlsx"
  File "..\..\assets\templates\blank.pptx"
  ExecWait '"$INSTDIR\artcraft-windows-integrator.exe" --install' $0
  StrCmp $0 0 +3
    MessageBox MB_ICONSTOP "Integration failed (code $0). Installed files retained for diagnosis."
    Abort
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArtCraftIntegrator" "DisplayName" "ArtCraft Windows Integrator"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArtCraftIntegrator" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  CreateShortcut "$SMPROGRAMS\ArtCraft Windows Integrator.lnk" "$INSTDIR\artcraft-windows-integrator.exe"
SectionEnd
Section "Uninstall"
  ExecWait '"$INSTDIR\artcraft-windows-integrator.exe" --uninstall' $0
  StrCmp $0 0 +3
    MessageBox MB_ICONSTOP "Integration cleanup failed. Files retained."
    Abort
  Delete "$INSTDIR\artcraft-windows-integrator.exe"
  Delete "$INSTDIR\blank.docx"
  Delete "$INSTDIR\blank.xlsx"
  Delete "$INSTDIR\blank.pptx"
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$SMPROGRAMS\ArtCraft Windows Integrator.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\ArtCraftIntegrator"
  RMDir "$INSTDIR"
SectionEnd

