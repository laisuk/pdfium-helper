@echo off
setlocal

set "ROOT=%~dp0crates\pdfium-helper-wasm"
set "PORT=8001"

if not exist "%ROOT%\examples\web\index.html" (
    echo ERROR: WASM demo directory not found.
    pause
    exit /b 1
)

if not exist "%ROOT%\examples\web\pkg\pdfium_helper_wasm.js" (
    echo ERROR: Build the WASM package first using scripts\build_wasm.cmd
    pause
    exit /b 1
)

rem Serve from the crate root so shared JS modules remain accessible.
start "PDFium WASM Demo - Close to Stop" /MIN /D "%ROOT%" cmd /k "py -m http.server %PORT% --bind 127.0.0.1"

rem Allow the local HTTP server time to start.
timeout /t 1 /nobreak >nul
start "" "http://localhost:%PORT%/examples/web/"

endlocal