// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2026 Unkernel contributors
use smoltcp::phy::{self, Device, DeviceCapabilities, Medium};
use smoltcp::time::Instant;
use std::collections::VecDeque;

const QUEUE_LIMIT: usize = 64;
pub const MTU: usize = 1514;

#[derive(Default)]
pub struct Ethernet {
    pub input: Option<Vec<u8>>,
    pub output: VecDeque<Vec<u8>>,
}

impl Ethernet {
    pub fn can_accept(&self) -> bool {
        self.input.is_none() && self.output.len() < QUEUE_LIMIT
    }
}

pub struct Rx(Vec<u8>);
pub struct Tx<'a>(&'a mut VecDeque<Vec<u8>>);

impl phy::RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut frame = vec![0; len];
        let result = f(&mut frame);
        self.0.push_back(frame);
        result
    }
}

impl Device for Ethernet {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = MTU;
        // kwnet advertises TCP checksum offload to Linux.
        caps.checksum.tcp = phy::Checksum::Tx;
        caps.checksum.ipv4 = phy::Checksum::Tx;
        caps
    }
    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        if self.output.len() >= QUEUE_LIMIT {
            return None;
        }
        Some((Rx(self.input.take()?), Tx(&mut self.output)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        (self.output.len() < QUEUE_LIMIT).then_some(Tx(&mut self.output))
    }
}
