@echo off
rem Double-click this to start the guide. Close it at any time; it picks up where it stopped.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0release-guide.ps1" %*
pause
