#!/bin/sh
# Builds the driver package into the folder given, or "prebuilt": the DLL, its INF and an
# unsigned catalog. The installer signs it on the PC it's for.
#
# Needs clang from llvm-mingw, and the folder "c" of Microsoft's NuGet package
# Microsoft.Windows.WDK.x64, given as WDK.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here/prebuilt}
umdf=2.31
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# clang wants an enum defined before an inline function takes one; Microsoft's
# compiler doesn't mind.
cp -r "$WDK/Include/wdf/umdf/$umdf" "$work/inc"
sed -i 's/^typedef enum _WDF_REQUEST_TYPE WDF_REQUEST_TYPE;/#define WDF_REQUEST_TYPE int/' "$work/inc/wdfdevice.h"
printf '\n#undef WDF_REQUEST_TYPE\n' >> "$work/inc/wdfdevice.h"

clang --target=x86_64-w64-windows-gnu -c -O2 -Wall -Wextra -Werror -fms-extensions \
  -mguard=cf -fstack-protector-strong \
  -DUNICODE -D_UNICODE -D_AMD64_ -D_WIN64 -D_WIN32_WINNT=0x0A00 -DNTDDI_VERSION=0x0A00000C \
  -DUMDF_VERSION_MAJOR=2 -DUMDF_VERSION_MINOR=31 -DUMDF_USING_NTSTATUS \
  -include "$here/mingw_compat.h" -isystem "$work/inc" \
  "$here/pcdrop_regs.c" -o "$work/regs.o"
mkdir -p "$out"
rm -f "$out"/pcdrop_regs.*
clang --target=x86_64-w64-windows-gnu -shared -static -s -mguard=cf \
  "$work/regs.o" "$WDK/Lib/wdf/umdf/x64/$umdf/WdfDriverStubUm.lib" \
  -lntdll -lmincore -Wl,--no-insert-timestamp -o "$out/pcdrop_regs.dll"
cp "$here/pcdrop_regs.inf" "$out/"

export MSYS2_ARG_CONV_EXCL='*'
dir=$(cygpath -w "$out")
"$WDK"/tools/*/x64/infverif.exe /w "$dir\\pcdrop_regs.inf"
"$WDK"/bin/*/x86/Inf2Cat.exe "/driver:$dir" /os:10_VB_X64 /uselocaltime
