/* SPDX-License-Identifier: MIT */
/* What the register driver and crates/ac3168/src/win.rs agree on.
 * Adapted from winawdl (see LICENSE.winawdl). */
#pragma once
#include <initguid.h>

/* {5f1d9a52-8c0b-4d6e-9b37-41c2e07fa3d8} */
DEFINE_GUID(GUID_DEVINTERFACE_PCDROP_REGS, 0x5f1d9a52, 0x8c0b, 0x4d6e, 0x9b,
            0x37, 0x41, 0xc2, 0xe0, 0x7f, 0xa3, 0xd8);

#define REGPROXY_VERSION 1u
#define REGPROXY_MAX_OPS 4096u
#define REGPROXY_MAX_CLOSE_OPS 32u

#define IOCTL_REGPROXY_GET_INFO                                                \
  CTL_CODE(FILE_DEVICE_UNKNOWN, 0x800, METHOD_BUFFERED, FILE_ANY_ACCESS)
#define IOCTL_REGPROXY_BATCH                                                   \
  CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801, METHOD_BUFFERED, FILE_ANY_ACCESS)
/* Stores register writes the driver replays when the handle closes, so DMA a
 * client enabled is stopped however it dies. An empty input clears the list. */
#define IOCTL_REGPROXY_SET_CLOSE_OPS                                           \
  CTL_CODE(FILE_DEVICE_UNKNOWN, 0x802, METHOD_BUFFERED, FILE_ANY_ACCESS)

enum {
  REGPROXY_READ = 0,
  REGPROXY_WRITE = 1,
  REGPROXY_SET_BITS = 2,   /* register |= value */
  REGPROXY_CLEAR_BITS = 3, /* register &= ~value */
};

#pragma pack(push, 1)
typedef struct _REGPROXY_INFO {
  unsigned int version;
  unsigned int bar_len;
  unsigned long long bar_phys; /* translated, as the CPU sees it */
  unsigned int direct_mapped;  /* 1 = host maps the BAR, 0 = system calls */
} REGPROXY_INFO;

/* Offsets must be naturally aligned for their width; clients split the rest. */
typedef struct _REGPROXY_OP {
  unsigned int offset;
  unsigned int value;  /* in for writes and bit ops, out for reads */
  unsigned char width; /* 1, 2 or 4 */
  unsigned char kind;  /* REGPROXY_READ and friends */
  unsigned short reserved;
} REGPROXY_OP;
#pragma pack(pop)
