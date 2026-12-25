@echo off
setlocal

rem In a release archive the program lies next to this file.
set "APP=%~dp0media-to-mp3.exe"

rem In the source folder: build what has changed (nothing to do takes no time), then run that.
if not defined CARGO_HOME if exist "E:\tools\rust\cargo\bin\cargo.exe" (
    set "RUSTUP_HOME=E:\tools\rust\rustup"
    set "CARGO_HOME=E:\tools\rust\cargo"
)
if defined CARGO_HOME set "PATH=%CARGO_HOME%\bin;%PATH%"
if exist "%~dp0Cargo.toml" (
    set "APP=%~dp0target\release\media-to-mp3.exe"
    cargo build --release --manifest-path "%~dp0Cargo.toml" || (
        echo [media-to-mp3] The build failed. It needs Rust from https://rustup.rs
        pause
        exit /b 1
    )
)

"%APP%" %*
exit /b %ERRORLEVEL%
