@echo off
chcp 65001 >nul
dotnet run --project "%~dp0App"
if errorlevel 1 pause
