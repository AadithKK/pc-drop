//! Register access.

use std::io;
use std::time::{Duration, Instant};

use crate::regs::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OpKind {
    Read = 0,
    Write = 1,
    /// `register |= value`
    Set = 2,
    /// `register &= !value`
    Clear = 3,
}

/// One register access, laid out as the driver takes it.
#[derive(Debug, Clone, Copy)]
#[repr(C, packed)]
pub struct Op {
    pub offset: u32,
    /// In for everything but reads, where it's the result.
    pub value: u32,
    pub width: u8,
    pub kind: u8,
    pub reserved: u16,
}

impl Op {
    pub const fn new(kind: OpKind, offset: u32, value: u32) -> Op {
        Op {
            offset,
            value,
            width: 4,
            kind: kind as u8,
            reserved: 0,
        }
    }
    pub const fn write(offset: u32, value: u32) -> Op {
        Op::new(OpKind::Write, offset, value)
    }
    pub const fn read(offset: u32) -> Op {
        Op::new(OpKind::Read, offset, 0)
    }
}

/// The card's registers.
pub trait Mmio: Send {
    /// Runs the accesses in order, filling in what the reads returned.
    fn batch(&mut self, ops: &mut [Op]) -> io::Result<()>;
    /// Leaves accesses to run if this process goes away without stopping the
    /// card, so that it can't keep writing to memory that's no longer ours.
    fn set_close_ops(&mut self, ops: &[Op]) -> io::Result<()>;
}

/// The most accesses in one batch.
pub const MAX_BATCH: usize = 4096;

pub(crate) struct Regs {
    io: Box<dyn Mmio>,
    /// How many callers want the card kept awake.
    awake: u32,
}

impl Regs {
    pub fn new(io: Box<dyn Mmio>) -> Regs {
        Regs { io, awake: 0 }
    }

    pub fn batch(&mut self, ops: &mut [Op]) -> io::Result<()> {
        for chunk in ops.chunks_mut(MAX_BATCH) {
            self.io.batch(chunk)?;
        }
        Ok(())
    }

    pub fn set_close_ops(&mut self, ops: &[Op]) -> io::Result<()> {
        self.io.set_close_ops(ops)
    }

    pub fn read(&mut self, reg: u32) -> io::Result<u32> {
        let mut op = [Op::read(reg)];
        self.io.batch(&mut op)?;
        Ok(op[0].value)
    }

    pub fn write(&mut self, reg: u32, value: u32) -> io::Result<()> {
        self.io.batch(&mut [Op::write(reg, value)])
    }

    pub fn write8(&mut self, reg: u32, value: u8) -> io::Result<()> {
        let mut op = Op::write(reg, value.into());
        op.width = 1;
        self.io.batch(&mut [op])
    }

    pub fn set(&mut self, reg: u32, bits: u32) -> io::Result<()> {
        self.io.batch(&mut [Op::new(OpKind::Set, reg, bits)])
    }

    pub fn clear(&mut self, reg: u32, bits: u32) -> io::Result<()> {
        self.io.batch(&mut [Op::new(OpKind::Clear, reg, bits)])
    }

    /// Waits until `reg & mask == bits`. Says whether it did in time.
    pub fn poll(&mut self, reg: u32, bits: u32, mask: u32, limit: Duration) -> io::Result<bool> {
        let start = Instant::now();
        loop {
            // Looked at after the clock, so a slow turn still gets one look
            // past the deadline.
            let late = start.elapsed() >= limit;
            if self.read(reg)? & mask == bits {
                return Ok(true);
            }
            if late {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_micros(10));
        }
    }

    /// Keeps the card awake until the matching [`Regs::release`]. Its inner
    /// registers and memory can only be reached in between.
    pub fn hold(&mut self) -> io::Result<()> {
        if self.awake == 0 {
            self.set(CSR_GP_CNTRL, CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ)?;
            let awake = self.poll(
                CSR_GP_CNTRL,
                CSR_GP_CNTRL_REG_VAL_MAC_ACCESS_EN,
                CSR_GP_CNTRL_REG_FLAG_MAC_CLOCK_READY | CSR_GP_CNTRL_REG_FLAG_GOING_TO_SLEEP,
                Duration::from_millis(150),
            )?;
            if !awake {
                let v = self.read(CSR_GP_CNTRL)?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("the Wi-Fi card didn't wake up (GP_CNTRL {v:#010x})"),
                ));
            }
        }
        self.awake += 1;
        Ok(())
    }

    pub fn release(&mut self) -> io::Result<()> {
        debug_assert!(self.awake > 0, "released more often than held");
        self.awake = self.awake.saturating_sub(1);
        if self.awake == 0 {
            self.clear(CSR_GP_CNTRL, CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ)?;
        }
        Ok(())
    }

    /// Drops every hold, for when the card is being stopped.
    pub fn release_all(&mut self) -> io::Result<()> {
        self.awake = 0;
        self.clear(CSR_GP_CNTRL, CSR_GP_CNTRL_REG_FLAG_MAC_ACCESS_REQ)
    }

    /// Runs `f` with the card held awake.
    pub fn held<T>(&mut self, f: impl FnOnce(&mut Regs) -> io::Result<T>) -> io::Result<T> {
        self.hold()?;
        let result = f(self);
        let released = self.release();
        let value = result?;
        released?;
        Ok(value)
    }

    /// Peripheral registers sit behind an address and data pair. The card
    /// must be held awake.
    pub fn prph_read(&mut self, addr: u32) -> io::Result<u32> {
        let mut ops = [
            Op::write(HBUS_TARG_PRPH_RADDR, prph_addr(addr)),
            Op::read(HBUS_TARG_PRPH_RDAT),
        ];
        self.io.batch(&mut ops)?;
        Ok(ops[1].value)
    }

    pub fn prph_write(&mut self, addr: u32, value: u32) -> io::Result<()> {
        self.io.batch(&mut [
            Op::write(HBUS_TARG_PRPH_WADDR, prph_addr(addr)),
            Op::write(HBUS_TARG_PRPH_WDAT, value),
        ])
    }

    /// Clears `mask`, then sets `bits`.
    pub fn prph_modify(&mut self, addr: u32, bits: u32, mask: u32) -> io::Result<()> {
        self.held(|r| {
            let v = r.prph_read(addr)?;
            r.prph_write(addr, (v & !mask) | bits)
        })
    }

    /// Reads the card's own memory.
    pub fn mem_read(&mut self, addr: u32, words: usize) -> io::Result<Vec<u32>> {
        self.held(|r| {
            let mut ops = vec![Op::read(HBUS_TARG_MEM_RDAT); words + 1];
            ops[0] = Op::write(HBUS_TARG_MEM_RADDR, addr);
            r.batch(&mut ops)?;
            Ok(ops[1..].iter().map(|o| o.value).collect())
        })
    }

    pub fn mem_write(&mut self, addr: u32, words: &[u32]) -> io::Result<()> {
        self.held(|r| {
            let mut ops = vec![Op::write(HBUS_TARG_MEM_WADDR, addr)];
            ops.extend(words.iter().map(|&w| Op::write(HBUS_TARG_MEM_WDAT, w)));
            r.batch(&mut ops)
        })
    }
}

const fn prph_addr(addr: u32) -> u32 {
    (addr & 0x000f_ffff) | (3 << 24)
}
