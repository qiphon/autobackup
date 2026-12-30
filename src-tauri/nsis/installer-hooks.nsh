; Tauri configures Run and Create desktop shortcut before this hook.
!macro NSIS_HOOK_PREFINISHPAGE
  !insertmacro MUI_FINISHPAGE_INTERFACE
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW AutoBackupShowLaunchOptions
  !define /redef MUI_FINISHPAGE_RUN_FUNCTION AutoBackupLaunch
  !define /ifndef AUTOBACKUP_ADMIN_VERB "runas"

  Var RunAsAdmin
  LangString runElevated 1033 "Run ${PRODUCTNAME} as administrator"
  LangString runElevated 2052 "以管理员身份运行 ${PRODUCTNAME}"
  LangString elevationFailed 1033 "${PRODUCTNAME} is installed. Administrator launch was cancelled or failed."
  LangString elevationFailed 2052 "${PRODUCTNAME} 已安装。管理员启动已取消或失败。"

  Function AutoBackupShowLaunchOptions
    ${If} ${RebootFlag}
      Return
    ${EndIf}
    ; Leave both native MUI controls and their handles intact. Elevation
    ; modifies the single Run action, including on a reinstall.
    ${NSD_CreateCheckbox} 120u 130u 195u 10u "$(runElevated)"
    Pop $RunAsAdmin
    ${If} $RunAsAdmin == "error"
      Return
    ${EndIf}
    SetCtlColors $RunAsAdmin "${MUI_TEXTCOLOR}" "${MUI_BGCOLOR}"
    ${NSD_OnClick} $mui.FinishPage.Run AutoBackupSelectLaunch
    ${NSD_OnClick} $RunAsAdmin AutoBackupSelectLaunch
  FunctionEnd

  Function AutoBackupSelectLaunch
    Pop $0
    ${NSD_GetState} $0 $1
    ${If} $0 == $RunAsAdmin
    ${AndIf} $1 == ${BST_CHECKED}
      ${NSD_Check} $mui.FinishPage.Run
    ${ElseIf} $0 == $mui.FinishPage.Run
    ${AndIf} $1 == ${BST_UNCHECKED}
      ${NSD_Uncheck} $RunAsAdmin
    ${EndIf}
  FunctionEnd

  Function AutoBackupLaunch
    ; MUI calls exactly one launch function. Never invoke Tauri's RunAsUser
    ; on the administrator path, including when the user declines UAC.
    ${NSD_GetState} $RunAsAdmin $0
    ${If} $0 == ${BST_CHECKED}
      SetOutPath "$INSTDIR"
      ClearErrors
      ExecShell "${AUTOBACKUP_ADMIN_VERB}" "$INSTDIR\${MAINBINARYNAME}.exe" "--require-admin" SW_SHOWNORMAL
      ${If} ${Errors}
        MessageBox MB_OK|MB_ICONINFORMATION "$(elevationFailed)"
        ClearErrors
      ${EndIf}
    ${Else}
      Call RunMainBinary
    ${EndIf}
  FunctionEnd
!macroend
