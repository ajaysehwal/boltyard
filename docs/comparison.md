[Boltyard](../README.md) / [Guides](../README.md#guides)

# Performance and comparison

These measurements describe one machine with cached images. The first run also downloads images.

## Performance

| Measurement | Result |
| --- | --- |
| App launch to an open window | 0.27 s |
| Create and start Bitcoin Core, two LND nodes and one Core Lightning node | 3.4 s |
| Start the same network again | 1.6 s |
| App memory, web view included | 92 MB |
| Disk image | 6.8 MB |

<sub>Medians on an Apple M4 with 16 GB and macOS 27.2: ten launches with no networks, and three
networks with their images already downloaded. Containers use memory of their own.</sub>

## Comparison with Polar

Polar is mature and does more. Boltyard focuses on being small, quick and scriptable.

| | Boltyard | Polar 4.0 |
| --- | --- | --- |
| Download, macOS on Apple silicon | 6.8 MB | 94 MB |
| Built with | Tauri 2, Rust | Electron 13 |
| Bitcoin Core, LND, Core Lightning | Yes | Yes |
| Lightning Terminal | Yes | Yes |
| Taproot Assets | In the terminal of a Lightning Terminal node | Yes |
| Eclair | Yes | Yes |
| LDK Server | Command line | No |
| Node images | Official, any published tag | Polar's own, a list per release, or custom |
| Public address for a phone | Built in | No |
| Tor for Lightning nodes | Built in | Not built in |
| Command line | Yes | No |
| Control by AI agents | Through the command line | MCP server |
| Node ports open to | This computer only | All network interfaces |
| Export and import | Yes, also from Polar | Yes |
| Payment simulations | Yes, one payment at a time | Yes |
| Tested on | macOS, Linux | macOS, Linux, Windows |
| Ready-made downloads | macOS on Apple silicon, Linux from v0.0.5 | macOS, Linux, Windows |

<sub>Checked in December 2026 against Polar 4.0.0 and its source code. Corrections are welcome.</sub>
