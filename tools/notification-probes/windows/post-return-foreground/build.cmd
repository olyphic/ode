@echo off
call C:\OdeBuildTools\Common7\Tools\VsDevCmd.bat -host_arch=arm64 -arch=arm64
if errorlevel 1 exit /b %ERRORLEVEL%
set "PATH=C:\Users\robb\.cargo\bin;%PATH%"
set "CARGO_PROFILE_DEV_DEBUG=0"
cd /d C:\ode
cargo +1.96.1 build --offline --manifest-path tools\notification-probes\windows\post-return-foreground\Cargo.toml --target aarch64-pc-windows-msvc --target-dir C:\ode\target -j 2
exit /b %ERRORLEVEL%
