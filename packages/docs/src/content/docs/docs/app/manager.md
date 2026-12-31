---
title: Manager
order: 2
---

Manager saves your AQW accounts and runs scripts, setups, and schedules across them. Open it from **View** → **Manager**, or set **Open at launch** to **Manager** in **Settings** → **General**.

## Accounts

Save logins and default servers in **Manager** to sign in and run scripts across accounts. Close an account's tab before changing its username or removing it.

**Restart scripts at launch** in **Settings** → **General** signs back in and restarts any scripts or queues that were running when you quit Mira.

## Setups

A setup groups accounts with an ordered queue of scripts to launch together from **Manager** or the [web dashboard](/docs/app/remote-access/). Each step can use a saved [preset](/docs/scripting/inputs/#presets) or the script's current [inputs](/docs/scripting/inputs/).

A setup can open its tabs in a dedicated window and in grid view. Starting a setup while an account is busy asks whether to replace its running work or skip busy accounts.

## Schedules

Open a saved setup with at least one account and one script. Choose **Add schedule**, then pick days and a local time.

By default, schedules replace running scripts and clear queues. **Restart interrupted scripts afterward** keeps the queue and restarts each interrupted script with its original inputs.

- Missed runs catch up once on launch or wake.
- Schedules take priority over **Restart scripts at launch**.
- Setups that share an account can't start at the same time.
