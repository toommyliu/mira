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

A schedule runs a setup at a fixed local time on chosen days of the week, configurable in **Manager** or the [web dashboard](/docs/app/remote-access/). A setup needs at least one script and one account before you can schedule it.

- Scheduled runs replace any running script and waiting queue on the setup's accounts.
- Schedules run while Mira is open. Missed runs while Mira is closed or your Mac is asleep catch up once on open or wake.
- A schedule due at launch takes priority over **Restart scripts at launch** on shared accounts.
- Two setups that share an account cannot start at the same time.
