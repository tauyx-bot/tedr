@echo off
setlocal
if exist "%~dp0runtime\node.exe" (
  "%~dp0runtime\node.exe" "%~dp0backend\launch.mjs"
) else (
  node "%~dp0backend\launch.mjs"
)
