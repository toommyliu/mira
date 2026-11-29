---
title: CoreBots options
order: 12
---

CoreBots options are the settings that most Skua scripts read, such as classes, gear, **Action delay**, and boosts. Each account has its own.

## Change CoreBots options

1. In **Scripts**, select **Skua** under **Packages**.
2. Open the **CoreBots** page beside **Scripts**.
3. Log in on the selected tab, then change the options.

Mira reads your inventory to list the classes and gear you can pick. It saves each account's options in `~/Mira/skua/options`.

## How CoreBots options combine with Mira's

Skua scripts read CoreBots options when they start. If a CoreBots option and one of Mira's script **Options** set the same thing, the CoreBots option wins.

Skua scripts take their rooms from **Private rooms** and **Room** on the **CoreBots** page. The room settings in **Options** don't apply to them.
