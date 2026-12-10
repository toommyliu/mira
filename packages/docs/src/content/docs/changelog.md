---
title: Changelog
description: What's new and fixed in each release of Mira.
contentsDepth: 2
---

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
