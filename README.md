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

By default, Mira runs the game in a [fork of Ruffle](https://github.com/toommyliu/ruffle)
embedded in the app. That fork is optimized for Apple silicon, so Mira won't
support other platforms.

Releases aren't notarized, so macOS blocks the first launch. Open Mira once,
then go to System Settings > Privacy & Security and click Open Anyway.

After that, Mira can update itself without macOS blocking it again.

## Mira Lite

Lite runs scripts without showing the game. Click the eye button on a signed-in
tab to switch modes, or choose **Launch in Lite** from an account’s menu in
**Manager**. [Switching modes](https://usemira.pages.dev/docs/app/getting-started/#mira-lite)
reconnects the character and can restart the running script.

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
- [Skua](https://github.com/auqw/Skua),
  [auqw/Scripts](https://github.com/auqw/Scripts/tree/Skua) and
  [l0newolf12/UltrasLW](https://github.com/l0newolf12/UltrasLW) for their C#
  scripting API and scripts.

## Disclaimer

Mira is an unofficial client, provided for educational purposes only. Use at
your own risk.
