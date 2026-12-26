---
title: Remote access
order: 4
---

The web dashboard lets you monitor tabs, run or stop scripts, log accounts back in, and control setups from a browser.

## Pair a browser

1. In **Settings** → **Remote access**, turn on **Web dashboard**.
2. Click **Pair**, then **Open**. If Tailscale is connected, choose **On this Mac** first.
3. Click **Connect** (pairing links expire after 5 minutes).

## Use it on your phone

1. Install [Tailscale](https://tailscale.com) on both your Mac and your phone, signed into the same tailnet.
2. Enable MagicDNS and HTTPS certificates in your Tailscale [DNS settings](https://login.tailscale.com/admin/dns).
3. In **Settings** → **Remote access**, turn on **Tailscale**.
4. Click **Pair**, choose **On another device**, and scan the QR code.

Only devices on your tailnet can reach the dashboard.

## Revoke a device

To sign a paired device out, click **Revoke** under **Paired devices**. Devices are also signed out automatically after 30 days without use.
