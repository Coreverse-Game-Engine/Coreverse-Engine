@echo off
setlocal DisableDelayedExpansion

rem Keep CMD intentionally minimal. Python handles paths, commands and logs.
set "RUNNER=%~dp0run_coreverse_cpp_validation.py"
if not exist "%RUNNER%" echo ERROR: Missing run_coreverse_cpp_validation.py next to this CMD file.
if not exist "%RUNNER%" exit /b 2

where python.exe >nul 2>nul
if not errorlevel 1 goto use_python
where py.exe >nul 2>nul
if errorlevel 1 goto no_python
py -3 "%RUNNER%"
exit /b %ERRORLEVEL%

:use_python
python "%RUNNER%"
exit /b %ERRORLEVEL%

:no_python
echo ERROR: Python 3 was not found. Add python.exe or the Python Launcher to PATH.
exit /b 127
