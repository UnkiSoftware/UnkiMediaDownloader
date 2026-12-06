@echo off
setlocal EnableExtensions DisableDelayedExpansion
title UnkiMediaDownloader
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0scripts\launch.ps1" "%~1"
set "UNKI_RESULT=%ERRORLEVEL%"
if not "%UNKI_RESULT%"=="0" if not "%UNKI_NO_PAUSE%"=="1" pause
exit /b %UNKI_RESULT%
