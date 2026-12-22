@echo off
cd /d "%~dp0"
if not "%~1"=="" (
 gmvault-web.exe serve "%~1"
 if errorlevel 1 pause
 exit /b
)
curl.exe --noproxy "*" -fs --max-time 3 http://127.0.0.1:8787/labels >nul
if not errorlevel 1 (
 start "" http://127.0.0.1:8787/
 exit /b
)
gmvault-web.exe serve mail.db
if errorlevel 1 pause
