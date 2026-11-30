@echo off
setlocal DisableDelayedExpansion

rem Keep CMD intentionally minimal. Python handles paths, commands and logs.
set "RUNNER=%~dp0run_coreverse_cpp_validation.py"
if not exist "%RUNNER%" echo ERROR: Missing run_coreverse_cpp_validation.py next to this CMD file.
if not exist "%RUNNER%" exit /b 2

rem "where python.exe" alone is not enough: Windows ships App Execution Alias stubs
rem (...\WindowsApps\python.exe) that exist even when no Python is installed, or that
rem point to a Python that was uninstalled ("The system cannot find the file ...").
rem Every candidate is therefore started once before it is used.
rem 1) The Python Launcher is the most reliable way to reach the newest installed Python 3.
where py.exe >nul 2>nul
if errorlevel 1 goto try_python
py -3 -c "import sys" >nul 2>nul
if errorlevel 1 goto try_python
py -3 "%RUNNER%" %*
exit /b %ERRORLEVEL%

:try_python
where python.exe >nul 2>nul
if errorlevel 1 goto no_python
python -c "import sys" >nul 2>nul
if errorlevel 1 goto no_python
python "%RUNNER%" %*
exit /b %ERRORLEVEL%

:no_python
echo ERROR: No working Python 3 was found.
echo        "where python.exe" may only list a broken Microsoft Store alias in WindowsApps.
echo        Install Python 3 from python.org with the Python Launcher ^(py.exe^), or turn off the
echo        python.exe / python3.exe aliases in Settings ^> Apps ^> Advanced app settings ^> App execution aliases.
exit /b 127
