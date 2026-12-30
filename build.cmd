@echo off
setlocal
cd /d "%~dp0"
if not exist rust\Cargo.toml (
  echo Run this script inside the ChatGPTnx project root.
  exit /b 1
)
if not defined NX_WEBVIEW2_LIB (
  echo NX_WEBVIEW2_LIB must point to WebView2LoaderStatic.lib for a Windows release build.
  echo Use the absolute path to the x64 static library from Microsoft.Web.WebView2.
  exit /b 1
)
if not exist "%NX_WEBVIEW2_LIB%" (
  echo NX_WEBVIEW2_LIB was not found: "%NX_WEBVIEW2_LIB%"
  exit /b 1
)
cargo build --manifest-path rust\Cargo.toml -p nx-desktop --bin ChatGPTnx --release
if errorlevel 1 exit /b 1
echo Built Rust release ChatGPTnx.exe.
