// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2026 Unkernel contributors
mod device;
use device::Ethernet;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::time::{Duration, Instant};
use smoltcp::wire::{
    EthernetAddress, EthernetFrame, EthernetProtocol, IpCidr, IpEndpoint, IpProtocol, Ipv4Address,
    Ipv4Packet, TcpPacket,
};
use std::cell::RefCell;
use wasi::io::streams::{InputStream, OutputStream, StreamError};
use wasi::sockets::{
    instance_network,
    network::{ErrorCode, IpAddressFamily, IpSocketAddress, Ipv4SocketAddress},
    tcp::{ShutdownType, TcpSocket},
    tcp_create_socket,
};

wit_bindgen::generate!({ path: "world.wit", world: "gateway" });

const MAX_FLOWS: usize = 16;
const BUFFER: usize = 32 * 1024;
const MAC: EthernetAddress = EthernetAddress([0x52, 0x54, 0, 0x12, 0x35, 2]);
const GATEWAY: Ipv4Address = Ipv4Address::new(10, 0, 2, 2);
const GUEST: Ipv4Address = Ipv4Address::new(10, 0, 2, 15);

fn now() -> Instant {
    Instant::from_millis((wasi::clocks::monotonic_clock::now() / 1_000_000) as i64)
}

struct Flow {
    handle: SocketHandle,
    source: u16,
    remote: (Ipv4Address, u16),
    // Drop child streams before the socket which owns them.
    streams: Option<(InputStream, OutputStream)>,
    host: TcpSocket,
    sent_fin: bool,
    host_eof: bool,
    started: Instant,
}

impl Flow {
    fn pump(&mut self, guest: &mut Socket<'_>, time: Instant) -> Result<(), ()> {
        if time - self.started > Duration::from_secs(10) && self.streams.is_none() {
            return Err(());
        }
        if self.streams.is_none() {
            match self.host.finish_connect() {
                Ok(pair) => self.streams = Some(pair),
                Err(ErrorCode::WouldBlock) => return Ok(()),
                Err(_) => return Err(()),
            }
        }
        if !matches!(
            guest.state(),
            State::Established
                | State::CloseWait
                | State::FinWait1
                | State::FinWait2
                | State::Closing
                | State::LastAck
        ) {
            return Ok(());
        }
        let (input, output) = self.streams.as_ref().unwrap();
        if guest.can_recv() {
            let quota = output.check_write().map_err(|_| ())? as usize;
            if quota > 0 {
                guest
                    .recv(|data| {
                        let n = data.len().min(quota);
                        match output.write(&data[..n]) {
                            Ok(()) => (n, Ok(())),
                            Err(_) => (0, Err(())),
                        }
                    })
                    .map_err(|_| ())??;
            }
        }
        if !guest.may_recv() && !self.sent_fin {
            self.host.shutdown(ShutdownType::Send).map_err(|_| ())?;
            self.sent_fin = true;
        }
        if guest.can_send() && !self.host_eof {
            let capacity = guest.send_capacity() - guest.send_queue();
            match input.read(capacity as u64) {
                Ok(bytes) if !bytes.is_empty() => {
                    let sent = guest.send_slice(&bytes).map_err(|_| ())?;
                    debug_assert_eq!(sent, bytes.len());
                }
                Ok(_) => (),
                Err(StreamError::Closed) => {
                    self.host_eof = true;
                    guest.close();
                }
                Err(_) => return Err(()),
            }
        }
        Ok(())
    }
}

struct Gateway {
    device: Ethernet,
    iface: Interface,
    sockets: SocketSet<'static>,
    flows: Vec<Flow>,
}

impl Gateway {
    fn new() -> Self {
        let mut device = Ethernet::default();
        let mut config = Config::new(MAC.into());
        config.random_seed = wasi::random::random::get_random_u64();
        let mut iface = Interface::new(config, &mut device, now());
        iface.update_ip_addrs(|ips| ips.push(IpCidr::new(GATEWAY.into(), 24)).unwrap());
        iface.routes_mut().add_default_ipv4_route(GATEWAY).unwrap();
        iface.set_any_ip(true);
        Self {
            device,
            iface,
            sockets: SocketSet::new(vec![]),
            flows: vec![],
        }
    }

    fn syn(frame: &[u8]) -> Option<(u16, Ipv4Address, u16)> {
        let eth = EthernetFrame::new_checked(frame).ok()?;
        if eth.ethertype() != EthernetProtocol::Ipv4 || eth.dst_addr() != MAC {
            return None;
        }
        let ip = Ipv4Packet::new_checked(eth.payload()).ok()?;
        if ip.src_addr() != GUEST
            || ip.dst_addr().is_multicast()
            || ip.dst_addr().is_unspecified()
            || ip.dst_addr().is_broadcast()
            || ip.next_header() != IpProtocol::Tcp
            || ip.more_frags()
            || ip.frag_offset() != 0
        {
            return None;
        }
        let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
        if !tcp.syn() || tcp.ack() || tcp.rst() || tcp.fin() {
            return None;
        }
        Some((tcp.src_port(), ip.dst_addr(), tcp.dst_port()))
    }

    fn listen(&mut self, source: u16, ip: Ipv4Address, port: u16) {
        if self.flows.len() >= MAX_FLOWS
            || self
                .flows
                .iter()
                .any(|f| f.remote == (ip, port) && f.source == source)
        {
            return;
        }
        let Ok(host) = tcp_create_socket::create_tcp_socket(IpAddressFamily::Ipv4) else {
            return;
        };
        let [a, b, c, d] = ip.octets();
        let dest = IpSocketAddress::Ipv4(Ipv4SocketAddress {
            address: (a, b, c, d),
            port,
        });
        if host
            .start_connect(&instance_network::instance_network(), dest)
            .is_err()
        {
            return;
        }
        let mut guest = Socket::new(
            SocketBuffer::new(vec![0; BUFFER]),
            SocketBuffer::new(vec![0; BUFFER]),
        );
        guest.set_timeout(Some(Duration::from_secs(60)));
        if guest.listen(IpEndpoint::new(ip.into(), port)).is_err() {
            return;
        }
        let handle = self.sockets.add(guest);
        self.flows.push(Flow {
            handle,
            source,
            remote: (ip, port),
            host,
            streams: None,
            sent_fin: false,
            host_eof: false,
            started: now(),
        });
    }

    fn poll(&mut self) {
        let time = now();
        self.iface.poll(time, &mut self.device, &mut self.sockets);
        for flow in &mut self.flows {
            let guest = self.sockets.get_mut::<Socket>(flow.handle);
            if flow.pump(guest, time).is_err() {
                guest.abort();
            }
        }
        // Give smoltcp a chance to send the final RST before removing closed flows.
        self.iface.poll(time, &mut self.device, &mut self.sockets);
        self.flows.retain(|flow| {
            let guest = self.sockets.get::<Socket>(flow.handle);
            if guest.state() == State::Closed
                || (guest.state() == State::Listen && time - flow.started > Duration::from_secs(10))
            {
                self.sockets.remove(flow.handle);
                return false;
            }
            true
        });
    }
}

thread_local! { static NET: RefCell<Gateway> = RefCell::new(Gateway::new()); }
struct Component;
impl exports::unkernel::wasi_net::ethernet::Guest for Component {
    fn transmit(frame: Vec<u8>) {
        if frame.len() > 65535 + 14 {
            return;
        }
        NET.with_borrow_mut(|net| {
            // A saturated virtual NIC drops incoming frames and lets TCP retransmit.
            if !net.device.can_accept() {
                return;
            }
            if let Some((source, addr, port)) = Gateway::syn(&frame) {
                net.listen(source, addr, port);
            }
            net.device.input = Some(frame);
            net.poll();
        });
    }
    fn receive() -> Vec<u8> {
        NET.with_borrow_mut(|net| {
            if net.device.output.is_empty() {
                net.poll();
            }
            net.device.output.pop_front().unwrap_or_default()
        })
    }
}
export!(Component);
