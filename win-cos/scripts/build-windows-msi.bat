@echo off
REM Build LCN-Viewer MSI installer for Windows
REM Requires: Rust toolchain, WiX Toolset v3.x

echo === Building LCN-Viewer for Windows ===

echo.
echo [1/3] Building release binary...
cargo build --release
if %errorlevel% neq 0 (
    echo Build failed!
    exit /b %errorlevel%
)

echo.
echo [2/3] Compiling WiX installer...
candle wix\main.wxs -o target\wix\main.wixobj -dTargetDir=target\release\
if %errorlevel% neq 0 (
    echo WiX candle failed! Make sure WiX Toolset is installed.
    exit /b %errorlevel%
)

echo.
echo [3/3] Linking MSI package...
light target\wix\main.wixobj -o target\wix\lcn-viewer-0.1.0-x64.msi -ext WixUIExtension
if %errorlevel% neq 0 (
    echo WiX light failed!
    exit /b %errorlevel%
)

echo.
echo === MSI package created: target\wix\lcn-viewer-0.1.0-x64.msi ===
dir target\wix\lcn-viewer-0.1.0-x64.msi
