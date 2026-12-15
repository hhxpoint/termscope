#!/usr/bin/env sh
# TermScope dev environment for Git Bash on this machine.
# Reuses the Rust toolchain and MSVC/Windows SDK build tools already installed
# on the host (shared with the sibling Rust workspace; nothing is reinstalled).
# INCLUDE + the SDK bin directory are required because the desktop shell
# compiles C/C++ build scripts and Win32 resources (rc.exe), not just Rust.
#
# Usage:  source scripts/dev-env.sh && cargo build
export PATH="/d/develop_tool/VS/VC/Tools/MSVC/14.43.34808/bin/Hostx64/x64:/d/develop_tool/VS/Windows Kits/10/bin/10.0.22621.0/x64:$HOME/.cargo/bin:$PATH"
export LIB='D:\develop_tool\VS\VC\Tools\MSVC\14.43.34808\lib\x64;D:\develop_tool\VS\Windows Kits\10\Lib\10.0.22621.0\um\x64;D:\develop_tool\VS\Windows Kits\10\Lib\10.0.22621.0\ucrt\x64'
export INCLUDE='D:\develop_tool\VS\VC\Tools\MSVC\14.43.34808\include;D:\develop_tool\VS\Windows Kits\10\Include\10.0.22621.0\um;D:\develop_tool\VS\Windows Kits\10\Include\10.0.22621.0\ucrt;D:\develop_tool\VS\Windows Kits\10\Include\10.0.22621.0\shared'
