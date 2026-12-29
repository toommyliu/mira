---
# Each release writes its notes here and to CHANGELOG.md. Pull requests don't edit either file.
title: Changelog
description: What's new and fixed in each release of Mira.
contentsDepth: 2
---

## 0.7.3

December 29, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.7.3)

### New

- **Retry map load.** Right-click the game while a map is stuck loading to reload it without leaving the room.
- Scripts can use Fs.json to update a JSON file from several tabs without losing changes.
- Scripts can react when a file in the data folder changes with Fs.watch.
- Scripts can create a file only when it doesn't exist yet with Fs.create.
- Scripts can read a large or growing file in chunks by passing an offset to Fs.read.

### Bugfixes and improvements

- Shortcuts set in Settings → Shortcuts no longer trigger while typing in the game's chat or login fields.
- Checkboxes and switches line up with their labels, including account names in Manager.

## 0.7.2

December 27, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.7.2)

### Breaking changes

- Class items have a quantity of 1 in scripts, and their class points are in Item.classPoints.
- Skua scripts that subscribe to Bot.Events.ReloginTriggered fail with an error, since it never fired.

### New

- **Restart scripts at launch.** Turn it on in Settings → General to restart scripts and queues after quitting.
- Assistive apps and Computer Use agents can open menus, edit searches and use dialogs.

### Bugfixes and improvements

- Switching tabs or layouts keeps the current picture on screen until the next game is ready.
- Hidden tabs use less memory.
- Auto attack, hunts and Skua scripts do less work, most of all in rooms with many monsters.
- Queued scripts with missing inputs ask for them instead of staying on Starting.
- Offline and starting tabs show one status instead of two.
- Account rows in Manager highlight under the pointer.
- Farming starts each fight at the first step of the rotation.
- Army taunts stay in turn after a missed cast or a respawn.
- /goto no longer waits 20 seconds when the other player enters the room before travel starts.
- Skua scripts that turn on EnableCounterHandler pause attacks until the last counterattack fades.
- CoreBots can jump to cells that aren't in the map's current scene.
- Skua message boxes show the buttons the script asked for, such as Retry or Cancel.
- Skua scripts that are slow to stop no longer hold up scripts in other tabs.
- Skua script options keep their decimals on Macs that use a decimal comma.
- CoreBots settings mark out-of-range numbers while typing.
- Starting Skua scripts from the dashboard no longer times out while they compile.
- Loader/grabber counts house items and updates Owned after a pickup.
- Item events in scripts also fire for repeat pickups of the same item.
- Movement and skill keys no longer stick when released with Option held.
- Tabs show sign-ins and disconnects while the game's right-click menu is open.
- Switching accounts in a tab no longer keeps the previous character's frame rate.
- Performance stats stay inside their game after a resize or layout change.
- New windows focus their first game, so Enter works without a click.
- Closing a dialog with Escape returns typing to the field that opened it.
- App and package downloads can run past five minutes on slow connections.

## 0.7.1

December 26, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.7.1)

### Bugfixes and improvements

- Settings → Remote access asks whether to pair on this Mac or another device when Tailscale is connected.
- Settings → Shortcuts groups display and navigation shortcuts under View.
- Settings has sidebar icons and a rounded content frame.
- Windows drag only from their top row.
- The dashboard's Edit setup dialog keeps its scripts in place while the script list loads.

## 0.7.0

December 26, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.7.0)

### Breaking changes

- Setups run one shared list of scripts, so accounts that had their own script or preset move to separate setups.
- Continue is gone from setups, and Start always runs their scripts from the first one.
- Setups launch in Manager's account list order instead of an order of their own.
- Schedules set to daily reset now run at that time on the Mac's clock and no longer follow New York time.
- Customize tabs… is gone from the sidebar, and every tab uses the same two-line layout.
- Script calls fail with an error when a number, duration or target is invalid instead of ignoring it.

### New

- **Redesigned Manager.** Overview puts accounts that need attention first, and each account has a queue and log.
- **Redesigned web dashboard.** It matches Manager, edits setups, schedules and queues, and changes servers.
- **Script queues in setups.** In Edit setup, add several scripts or presets and drag them into the order to run.
- **Actions on several accounts.** Tick accounts in Overview to log in, run, stop, restart or close them together.
- **Statuses in the sidebar.** Tabs show their script and activity, with an amber dot on those that need attention.
- **Tabs that move between windows.** Drag a tab out of the sidebar for a new window, or onto another window's sidebar.
- **Redact.** Turn on Settings → General → Redact to hide names, gear, chat, gold and rooms when sharing the screen.
- **UltrasLW.** With Skua installed, choose Scripts → Install package → UltrasLW to add army scripts for ultra bosses.
- **Minimal rendering for Skua.** In Scripts → CoreBots, turn on Minimal rendering to stop drawing during Anti-lag.
- Run script in Manager and on the dashboard sets the script, inputs, preset and accounts in one dialog.
- The dashboard can set Skua script options, search and export logs, redact names and switch themes.
- Press ⌘K to search in Manager and on the dashboard, or to pick a tab in tool windows.
- ⌘-click or Shift-click sidebar tabs to move or close several at once.
- Drag the sidebar's edge to resize it, or all the way left to hide it.

### Bugfixes and improvements

- Ruffle is updated for better performance.
- Idle tabs, hidden tabs and Skua scripts make fewer calls into the game.
- Script prompts and input forms cover only their own tab, so other tabs stay usable.
- Auto relogin reconnects after a drop that follows a failed or redirected server switch.
- Tabs keep showing that they are reconnecting until the character is online.
- Editing auto relogin settings no longer logs in a tab that was logged out by hand.
- Skua scripts no longer leave a tab at 10 FPS after running with Anti-lag.
- The tab picker in tool windows shows each tab's status and when it follows the selected tab.
- The tab menu no longer lists Grid view, which stays in the sidebar, the View menu and on ⌃⌘G.
- The dashboard's server list shows ping and lets members pick full servers.
- Menus stay open when the pointer moves diagonally, and submenus scroll with the keyboard.
- Window contents no longer stretch and jump during a resize.
- About follows the Light or Dark appearance setting.
- The app icon, install window and docs landing page have a new look.
- Names in script calls match despite extra spaces, and event filters also ignore case.
- Events.on, Packets.on and Session.on keep listening when started inside Wait.forEvent or Wait.forPacket.
- Script calls accept objects with extra fields instead of failing.
- Settings.update and Quests.register accept the null values that Settings.get and Quests.getRegistered return.
- Combat.farm and item checks treat a quantity of 0 or less as already met.
- Army.joinMap accepts map names that already include a room number.
- Script.beep plays at most 16 times per call.
- Editors recognize queueMicrotask, atob and btoa in scripts.

## 0.6.0

December 20, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.6.0)

### Breaking changes

- Faction.id and Player.getFactions are removed in favor of Faction.factionId and Player.factions.getAll.

### New

- **Input presets.** Save as preset keeps several named sets of inputs for one script, beyond the last values used.
- Setups in Manager can run a different script or preset on each account.
- Skua scripts no longer need .NET installed, since the runtime downloads the first time a C# script runs.
- Install package reads the branch from the GitHub link and installs in the background, with Cancel and Retry.

### Bugfixes and improvements

- Skill rotations count haste instead of waiting out the full base cooldown.
- Skipped cutscenes no longer block cell jumps and quest turn-ins.
- Tabs share cached game files, so new tabs and later launches download less.
- App updates download a smaller patch when one is available.
- Skua scripts start faster after their first run.
- The web dashboard's script picker lists Skua scripts.
- Skua log lines show one timestamp.
- Windows keep moving when macOS declines a title bar drag.
- Bank.load and Quests.getMaxTurnIns are deprecated in favor of Bank.open and Quests.canComplete.
- Saved script inputs carry over on upgrade, and the startup window offers Retry if that step fails.

## 0.5.5

December 17, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.5.5)

### Bugfixes and improvements

- Skua scripts that use older versions of CoreBots can now start.

## 0.5.4

December 17, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.5.4)

### Bugfixes and improvements

- Ruffle is updated for better performance.
- Grid tiles stay sharp when focus changes and use about half the memory.
- A second copy of the app takes over the web dashboard once the first turns it off or quits.

## 0.5.3

December 15, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.5.3)

### Bugfixes and improvements

- Ruffle is updated for better performance.
- Scripts keep running when the game disconnects during an action cooldown.
- Stop ends a script within the grace period, even while it waits on a subscription or calls Script.exit.
- Player.joinMap returns false when the map is event-locked or unavailable.
- Public map joins leave private rooms, and trips to the forge and museum follow room preferences.
- Player.walkTo no longer times out on long walks.
- Quests.accept succeeds when the quest was accepted during its cooldown wait.
- Loading quests with an ID of 0 or below no longer delays the other quests by ten seconds.
- Army.takeTurns passes the turn when a callback returns nothing, and Army.loopTaunt takes skipWhen per player.
- Player.rest returns false in combat.
- Fs.readJson and Http.json read JSON that starts with a byte order mark.
- Text holding half of an emoji no longer stops a script.
- Overdue timers run in deadline order.
- Script callbacks can open nested subscriptions, and ones that return a plain value report a clear error.
- TypeScript flags HP and MP percentages outside 0% to 100% in combat profiles.
- Error stack traces point to the right line when a script path contains parentheses.
- Errors after a failed memory allocation keep their message and stack.
- Session subscriptions get one update when a tab closes.

## 0.5.2

December 14, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.5.2)

### New

- Scripts can react to monster counterattacks with counterAttackStart and counterAttackStop events.
- Scripts can stop event, packet and session listeners from the returned handle or inside the callback.

## 0.5.1

December 13, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.5.1)

### New

- Press ⌘⇧T to reopen the last closed account tab.
- Double-click a grid tile or sidebar tab to open it in single view.
- Scripts can show live updates in the app and on paired dashboards with Script.status.

### Bugfixes and improvements

- The game stays sharp and responsive when switching tabs or changing the grid layout.
- Closing a window with running scripts now asks for confirmation.
- Closing a tab, window or account now respects safe stop.
- Live script logs resume when switching tabs on the dashboard.
- Weekly reset schedules stay on time across daylight saving changes.
- Stopping a script no longer redirects a queued login to another tab.
- Selecting a script folder’s current location no longer removes it from the Library.
- Failed preference saves are retried without repeated notifications.
- Completed armies release the memory used by their shared data.
- After a canceled wait, scripts can keep receiving subscription events.

## 0.5.0

December 12, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.5.0)

### New

- **Web dashboard.** Turn on Settings → Remote access → Web dashboard to control tabs, scripts and setups in a browser.
- Pair a browser on this Mac or turn on Tailscale to use the dashboard from another device.
- **Scheduled setups.** In Manager, choose Start → Schedule… to pick days and run at daily reset or a set time.
- **Automatic restarts.** In Scripts → Options, choose Restart or Relog when a script stalls or runs too long.
- Scripts can follow a character with Player.follow, even across servers when following another tab.
- Scripts can limit settings and quest, drop and boost registrations to one run with `{ temporary: true }`.
- Scripts can check quest completion and cooldowns with Quests.hasCompleted and Quests.isOnCooldown.
- **Quests.complete now defaults to the maximum number of turn-ins.** Pass `{ turnIns: 1 }` to turn in just once.
- Scripts can check faction ranks and reputation by name or ID with Player.factions.
- Scripts can read the character's AC balance with Player.getAcs.
- Scripts can pass shop listings directly to Shops.canBuy and Shops.buy.
- Script.inputs(inputs) infers the type of each input from its definition.

### Bugfixes and improvements

- Other windows stay responsive while tabs close.
- Manager handles large groups of tabs more efficiently.
- Combat pauses while the character changes cells or maps.
- If the game crashes in a tab, automation stops in that tab.
- Scripts queued for the same account while its tab opens no longer replace each other.
- Stopping a setup leaves other setups running on the same account.
- Changing a setup's script takes effect on the next run.
- A warning appears at login if the server clock disagrees with New York time.
- Skua alerts now appear in the script log, and Skua scripts can load individual quests again.
- Quests.get replaces Quests.load and returns the quest with its status, or null if it can't load.
- Faction objects now require factionId alongside the deprecated id field.
- Item checks with contains and Items.ensure use the item's quantity unless a second argument overrides it.
- Options number fields now enforce each setting's limits.
- Nightly builds show their build number and date.

## 0.4.0

December 10, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.4.0)

### New

- **Minimal rendering replaces Headless tabs.** Set a tab's Rendering to Minimal to run it without drawing.
- Minimal tabs show the account name and status.

### Bugfixes and improvements

- Minimal tabs use less memory.
- Auto attack no longer stalls when a player is targeted.
- The loading spinner fits in small grid tiles.
- An available update stays offered after a failed check.
- Renaming an account no longer deletes another character's settings.
- Scripts no longer miss events while busy.
- Bank.deposit works with house items.
- Player.joinMap handles cell names in any case.
- Settings.update and AutoRelogin.update accept any number.
- Scripts with a very long timer can be stopped.
- Skua stop handlers can sleep.

## 0.3.3

December 8, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.3.3)

### New

- Scripts can farm a monster until they hold a set quantity of a drop with Combat.farm.
- Scripts can check for items anywhere with Items.contains and withdraw bank items with Items.ensure.

### Bugfixes and improvements

- Stopping or killing a script no longer crashes the app.
- The game stays sharp while resizing.
- Updates and public script packages work when a GitHub token expires or is revoked.

## 0.3.2

December 6, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.3.2)

### New

- **Sidebar tab rows.** Right-click the sidebar and pick Customize tabs… to choose what each row shows.
- Scripts can read, write and list files in a shared data folder with mira/fs.
- Scripts can end a Session subscription early with close.

### Bugfixes and improvements

- Session.watch is renamed to Session.subscribe, and a subscription's next is renamed to take.
- Tabs and Skua scripts use less CPU.
- Status colors, disabled buttons and the dialog backdrop are softer.
- Walk speed and Frame rate share one row in the options form.
- The docs have a changelog, switch versions without reloading and fit on phones.

## 0.3.1

December 5, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.3.1)

### Bugfixes and improvements

- Ruffle is updated for better performance.
- Settings sections are laid out flat instead of in cards.
- The color picker keeps its hue when you pick white or a gray.

## 0.3.0

December 3, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.3.0)

### New

- **Skua scripts (experimental).** Install Skua from Windows → Scripts → Packages → + to run them. Needs .NET 10.
- **Headless tabs.** Turn on Settings → Client → Headless tabs to run new tabs at 2 FPS without drawing the game.
- Drag across the Scripts or Packets log to select lines.
- The Packets log selects and copies ranges with Shift, ⌘A and ⌘C, like the Scripts log.
- Scripts can see what every tab is doing and follow another tab's character, even into private rooms, with Session.
- Scripts can read and call into game state the API doesn't cover with Flash.
- Scripts can ask for a list of text, such as monster or map names.
- Scripts can equip outfits whose items are in the bank, and the outfit's look now shows.

### Bugfixes and improvements

- Ruffle is updated, and tabs use less CPU and memory over long sessions.
- Monsters from earlier maps no longer pile up in memory while Disable Self Animations is on.
- The game's Full Screen button toggles full screen.
- The game no longer blurs when leaving grid view.
- Clicking an inactive grid tile focuses it on the first click.
- Small grid tiles show performance stats as a single FPS line.
- The quest tracker scrolls with the mouse wheel.
- Auto relogin logs in again once an offline server comes back.
- Saved accounts with minimal rendering no longer time out while signing in at startup.
- Bundled script packages such as Dailies no longer install on first launch. Pick them from Recommended instead.
- ⌘{ and ⌘} are free for custom shortcuts. Ctrl+Tab and Ctrl+Shift+Tab still switch tabs.
- A script's try/catch now catches failed game calls and errors thrown inside callbacks.
- A misspelled enhancement name or invalid pairing is now a type error. Aliases such as dtl are gone.
- Editors pick up new script types without a restart.
- The docs match each release and have a menu to switch versions.
- The Scripts inspector keeps the file name visible in long script paths.

## 0.2.2

November 29, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.2.2)

- **Background tabs.** Unfocused tabs now run at 8 FPS.
- **Tool windows.** The Manager, Combat profiles and Packets windows have new layouts.
- **Game audio.** Sound keeps playing with Skip cutscenes on and returns after unmuting.

Plus 11 more fixes and improvements.

## 0.2.1

November 28, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.2.1)

- **Nightly update channel.** Settings → Updates can switch to nightly builds of the latest changes.
- **Kill and hunt wait for respawns.** Kill and hunt scripts wait for the next spawn instead of rescanning the map.
- **Scripts in the Windows menu.** Scripts opens from the game bar's Windows menu. Start and Stop stay on the bar.
- **Lighter hidden tabs.** Hidden tabs redraw the game every 5 seconds instead of twice a second.

Plus 1 more fix or improvement.

## 0.2.0

November 27, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.2.0)

- **Damage text and Aura text extras.** Every hit shows as it lands, and aura popups no longer repeat on refresh.
- **Timers extra.** Skill and aura cooldowns drain as a plain overlay that costs less GPU time than the game's sweep.
- **Loader and grabber source tabs.** The shown source refreshes on its own whenever the game changes it.
- **Cell jumps land on a real pad.** Cell names match in any case, and a missing pad falls back to one the cell has.
- **Auto attack starts right away.** Turning it on attacks immediately instead of a full tick later.

Plus 4 more fixes and improvements.

## 0.1.0

November 25, 2026 · [GitHub release](https://github.com/toommyliu/mira/releases/tag/v0.1.0)

Initial release.
