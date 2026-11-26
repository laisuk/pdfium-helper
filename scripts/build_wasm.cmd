@echo off
setlocal

rem Build the browser WASM package from its crate directory.
pushd "%~dp0..\crates\pdfium-helper-wasm" || exit /b 1

wasm-pack build --target web --release --out-dir examples/web/pkg
set "RESULT=%ERRORLEVEL%"

popd
endlocal & exit /b %RESULT%