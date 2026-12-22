@echo off
setlocal
"%~dp0gmvault-web.exe" %*
if errorlevel 1 pause
