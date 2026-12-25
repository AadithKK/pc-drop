/* What Microsoft's driver headers expect from its own SDK and compiler, for
 * building with clang and the mingw-w64 headers. */
#pragma once

#include <windows.h>
#include <specstrings.h>

#ifndef _Enum_is_bitflag_
#define _Enum_is_bitflag_
#endif
#ifndef __analysis_noreturn
#define __analysis_noreturn
#endif

/* C or C++, always inline. */
#ifndef CFORCEINLINE
#define CFORCEINLINE FORCEINLINE
#endif
#ifndef __control_entrypoint
#define __control_entrypoint(category)
#endif
