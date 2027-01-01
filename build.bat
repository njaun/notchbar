@echo off
rem Builds NotchBar in release mode using the Visual Studio C++ toolchain.
setlocal
set "VCVARS=C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat"
if exist "%VCVARS%" call "%VCVARS%" >nul
set "PATH=%PATH%;%USERPROFILE%\.cargo\bin"
cd /d "%~dp0"
cargo build --release %*
