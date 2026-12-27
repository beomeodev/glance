@echo off
setlocal
"%~dp0glance.exe" recover --confirm-1b7c
set "glance_code=%errorlevel%"
echo ExitCode=%glance_code%
pause
exit /b %glance_code%
