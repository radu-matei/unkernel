# WASI TCP backend for kwnet

This experimental component connects the Linux kwnet Ethernet driver to WASI 0.2 TCP sockets. Build it with the Rust wasm32-wasip2 target.

```sh
cargo build --manifest-path wasi-net/Cargo.toml --locked --release --target wasm32-wasip2
```

The component exports `unkernel:wasi-net/ethernet`. The kwnet.wat fragment wires the four existing driver imports to this interface. The embedding adapter calls `tick` when Linux polls or resumes and wires the exported `wasm_host_irqs` address after instantiation. Each receive interrupt delivers queued frames through NAPI. Each active outbound IPv4 TCP flow has a smoltcp endpoint facing Linux and a WASI TCP socket facing the destination. The adapter reads and writes those streams as they become ready. Linux programs perform their own DNS, application protocols and TLS.

Configure the guest interface as 10.0.2.15/24 with gateway 10.0.2.2. For DNS, glibc supports `options use-vc` in resolv.conf. Grant TCP port 53 to the chosen recursive resolver. Grant the destination IPs and ports separately in the host runtime. A Spin socket grant covers other services sharing that IP and port, and the resolver can receive arbitrary DNS questions. CDN address changes can require a manifest update.

Each instance admits 16 TCP flows with 32 KiB in each direction per flow and up to 64 outbound Ethernet frames. The guest's TCP offload can produce 64 KiB frames. The component supports active IPv4 TCP connections and ARP. UDP, incoming connections and IPv6 are outside this prototype. A parked instance advances its sockets when the embedder drives it again. Live connections share its lifetime.
