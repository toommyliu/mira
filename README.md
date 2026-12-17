<div align="center">
    <img src="assets/icon.png" title="Mira" alt="Mira logo" width="120" />
    <h1>Mira</h1>
    <p>
        An automation client for AdventureQuest Worlds on Apple silicon Macs.
    </p>
    <a href="https://usemira.pages.dev">Documentation</a>
    ·
    <a href="https://github.com/toommyliu/mira/releases">Releases</a>
</div>

## Download

Requires macOS 26 or later.

> [!NOTE]
> Mira is early, so expect rough edges. Please open an issue for anything that
> hasn't been reported yet.

Download `Mira.dmg` from the
[latest release](https://github.com/toommyliu/mira/releases/latest) and drag
Mira into Applications.

Mira runs the game in a [fork of Ruffle](https://github.com/toommyliu/ruffle)
embedded in the app. That fork is optimized for Apple silicon, so Mira won't
support other platforms.

Releases aren't notarized, so macOS blocks the first launch. Open Mira once,
then go to System Settings > Privacy & Security and click Open Anyway.

After that, Mira can update itself without macOS blocking it again.

## Try a fix

Open the preview link from a maintainer or choose **Help → Try a Fix** in
Mira and enter the code. Review the build, then choose **Download and open**.
Mira Preview runs alongside your installed app. It copies your settings and
Mira-managed scripts into a temporary folder. Other script folders stay
shared. Sign in again if needed. Saved accounts and schedules stay in Mira.

Repeat the steps from the issue. Choose a result in the feedback window to
copy a reply and open the issue on GitHub. Paste, edit and post it there.
You can reopen the window from **Help → Share Preview Feedback** in Mira Preview.

Quit Mira Preview to remove the app and its temporary files. If a crash
leaves files behind, Mira removes them on its next launch.

Maintainers can run `pnpm preview <pr> <issue>` from the reviewed, pushed
head of an open PR in this repository. The Preview workflow publishes a
GitHub prerelease and prints the link and code in its summary. To retire a
code, run `gh release delete preview-<code> --cleanup-tag` in this repository.

## Scripts

A script is a TypeScript generator function.

```ts
import { Combat, Player } from "mira";

export default function* () {
  if (!(yield* Player.isReady())) return;
  while (true) {
    const prey = yield* Combat.hunt("Frogzard");
    if (prey === null) return;
    if (!(yield* Combat.kill({ monMapId: prey.monMapId }))) return;
  }
}
```

The [docs](https://usemira.pages.dev) cover the full API, and
[examples](examples) has very basic uses for it.

Mira can also run
[Skua's C# scripts](https://usemira.pages.dev/docs/scripting/skua/setup/),
though support is still experimental.

## Credits

Thanks to the people behind:

- [Ruffle](https://github.com/ruffle-rs/ruffle) for their Flash emulator.
- [Skua](https://github.com/auqw/Skua) and
  [auqw/Scripts](https://github.com/auqw/Scripts/tree/Skua) for their C#
  scripting API and scripts.

## Disclaimer

Mira is an unofficial client, provided for educational purposes only. Use at
your own risk.
