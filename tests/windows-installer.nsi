; Use real MUI controls and a copy of this test as the installed EXE.
!define /ifndef TEST_TARGET x86-unicode
Target ${TEST_TARGET}
Unicode true
Name "AutoBackup"
RequestExecutionLevel user
OutFile "${OUTPUT}"
!include MUI2.nsh
!include FileFunc.nsh
; Use the same shell dispatch without asking the test machine for UAC.
!define AUTOBACKUP_ADMIN_VERB "open"
!include "..\src-tauri\nsis\installer-hooks.nsh"
!define PRODUCTNAME "AutoBackup"
!define MAINBINARYNAME "autobackup"
Var scenario
Var actions

!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunMainBinary
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Create desktop shortcut"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateOrUpdateDesktopShortcut
!insertmacro NSIS_HOOK_PREFINISHPAGE
!define ShowOptions "${MUI_PAGE_CUSTOMFUNCTION_SHOW}"
!define /redef MUI_PAGE_CUSTOMFUNCTION_SHOW VerifyLaunchOptions
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ${GetParameters} $scenario
  ${If} $EXEFILE == "${MAINBINARYNAME}.exe"
    ; Record what actually reached the installed process, without invoking UAC.
    FileOpen $0 "$EXEDIR\args.txt" w
    FileWrite $0 "args=$scenario"
    FileClose $0
    Quit
  ${EndIf}
FunctionEnd

Function RunMainBinary
  StrCpy $actions "$actions|normal"
FunctionEnd

Function CreateOrUpdateDesktopShortcut
  StrCpy $actions "$actions|shortcut"
FunctionEnd

!macro CheckOptions normal admin shortcut
  ${NSD_GetState} $mui.FinishPage.Run $0
  ${NSD_GetState} $RunAsAdmin $1
  ${NSD_GetState} $mui.FinishPage.ShowReadme $2
  ${If} "$0$1$2" != "${normal}${admin}${shortcut}"
    SetErrorLevel ${__LINE__}
    Quit
  ${EndIf}
!macroend

Function VerifyLaunchOptions
  Call ${ShowOptions}
  !insertmacro CheckOptions 1 0 1
  ${If} $scenario != "normal"
    ${If} $scenario == "admin-from-off"
      SendMessage $mui.FinishPage.Run ${BM_CLICK} 0 0
      !insertmacro CheckOptions 0 0 1
    ${EndIf}
    SendMessage $RunAsAdmin ${BM_CLICK} 0 0
    !insertmacro CheckOptions 1 1 1
    ${If} $scenario == "switch"
      SendMessage $RunAsAdmin ${BM_CLICK} 0 0
      !insertmacro CheckOptions 1 0 1
    ${ElseIf} $scenario == "none"
    ${OrIf} $scenario == "nothing"
      SendMessage $mui.FinishPage.Run ${BM_CLICK} 0 0
      !insertmacro CheckOptions 0 0 1
      ${If} $scenario == "nothing"
        SendMessage $mui.FinishPage.ShowReadme ${BM_CLICK} 0 0
        !insertmacro CheckOptions 0 0 0
      ${EndIf}
    ${ElseIf} $scenario == "admin-only"
      SendMessage $mui.FinishPage.ShowReadme ${BM_CLICK} 0 0
      !insertmacro CheckOptions 1 1 0
    ${EndIf}
  ${EndIf}
  GetDlgItem $0 $HWNDPARENT 1
  System::Call 'user32::PostMessageW(p r0, i ${BM_CLICK}, p 0, p 0)'
FunctionEnd

Function .onInstSuccess
  ${If} $scenario == "normal"
  ${OrIf} $scenario == "switch"
    StrCmp $actions "|normal|shortcut" noAdmin failed
  ${ElseIf} $scenario == "none"
    StrCmp $actions "|shortcut" noAdmin failed
  ${ElseIf} $scenario == "nothing"
    StrCmp $actions "" noAdmin failed
  ${ElseIf} $scenario == "admin-only"
    StrCmp $actions "" verifyAdmin failed
  ${ElseIf} $scenario == "admin"
  ${OrIf} $scenario == "admin-from-off"
    StrCmp $actions "|shortcut" verifyAdmin failed
  ${EndIf}
  Goto failed
  noAdmin:
    Sleep 500
    IfFileExists "$INSTDIR\args.txt" failed passed
  verifyAdmin:
    StrCpy $1 100
    ${Do}
      Sleep 50
      ${If} ${FileExists} "$INSTDIR\args.txt"
        FileOpen $0 "$INSTDIR\args.txt" r
        FileRead $0 $2
        FileClose $0
        StrCmp $2 "args=--require-admin" passed
      ${EndIf}
      IntOp $1 $1 - 1
    ${LoopUntil} $1 == 0
  failed:
    SetErrorLevel 2
    Return
  passed:
    SetErrorLevel 0
FunctionEnd

Section
  SetErrorLevel 1
  InitPluginsDir
  StrCpy $INSTDIR "$PLUGINSDIR\AutoBackup Test"
  CreateDirectory "$INSTDIR"
  CopyFiles /SILENT "$EXEPATH" "$INSTDIR\${MAINBINARYNAME}.exe"
SectionEnd
