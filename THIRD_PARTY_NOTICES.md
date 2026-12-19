# Third-Party Notices

Remoaster itself is licensed under the MIT License (see `LICENSE`).

## EasyTier (Bundled Sidecar Component)

Remoaster optionally bundles unmodified `easytier-core.exe` and `Packet.dll` as an
independent command-line sidecar subprocess (invoked exclusively in driverless
`--no-tun` user-space mode for cross-province / symmetric-NAT fallback connectivity).

- Project: EasyTier (https://github.com/EasyTier/EasyTier)
- Version: v2.6.4
- License: GNU Lesser General Public License v3.0 (LGPL-3.0)
- Full license text: `apps/remoaster-app/src-tauri/resources/easytier/LICENSE-EasyTier.txt`
- Source code: https://github.com/EasyTier/EasyTier/tree/v2.6.4

Users may replace `easytier/easytier-core.exe` and `easytier/Packet.dll` in the
installed application directory with compatible builds of EasyTier.
