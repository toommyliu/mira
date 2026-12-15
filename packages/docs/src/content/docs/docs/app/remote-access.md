---
title: Remote access
order: 4
---

The web dashboard shows your tabs and setups in a browser. From it, you can run and stop scripts, log accounts back in, and start and stop setups.

## Pair a browser

1. In **Settings** → **Remote access**, turn on **Web dashboard**.
2. Select **Pair…**, then **Open on this Mac**.
3. Select **Connect**.

A pairing link expires after 5 minutes.

## Use it on your phone

1. Install [Tailscale](https://tailscale.com) on the Mac and the phone, and sign in to the same tailnet.
2. In the Tailscale [DNS settings](https://login.tailscale.com/admin/dns), turn on MagicDNS and HTTPS certificates.
3. In **Settings** → **Remote access**, turn on **Tailscale**.
4. Select **Pair…** and scan the QR code.

Only devices in your tailnet can reach the dashboard.

## Revoke a device

Every paired device can control your tabs. To sign one out, select **Revoke** under **Paired devices**. A device that goes unused for 30 days is signed out.
