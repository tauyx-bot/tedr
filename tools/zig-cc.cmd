@echo off
setlocal
set args=
:next
if "%~1"=="" goto compile
if not "%~1"=="--target=x86_64-unknown-linux-musl" set args=%args% %1
shift
goto next
:compile
zig.exe cc -target x86_64-linux-musl %args%
