# Shared host services

`HostContext` captures a working directory and forwards requests to an installed
`HostProvider`. Both Foster execution backends use this boundary. The default
`SystemHost` supplies operating-system services, a monotonic clock origin, and a
TCP and PCM audio handle registries. Contexts sharing a provider also share its state and handles;
resources are released when closed or when the provider is finally dropped.

`AudioRequest` opens the default device, writes interleaved float32 little-endian
PCM, drains, or closes it. Providers deny audio by default. The system backend
uses CPAL, a bounded 16384-frame source queue, and a dedicated stream-owner thread.
Callbacks never execute Foster code. Mono/stereo input is converted to the device
format with linear rate conversion. Linux builds require ALSA development files
(`libasound2-dev` and `pkg-config` on Ubuntu). No external player is used.

The system provider releases network registry locks before blocking accept
operations; individual stream operations lock only the selected connection.
Host operations return errors rather than interpreting Foster values; each backend
adapts those results to its own representation. See the
[host-provider guide](../documentation/host-providers.md) for injection and readiness contracts.

From the repository root, run `cargo test -p foster-host --lib` and
`python tools/integration_tests.py --suite runtime cbridge --jobs 2`.
Host contracts are shared by both backends, so source changes trigger broad CI checks.
