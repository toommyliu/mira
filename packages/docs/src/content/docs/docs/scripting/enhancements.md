---
title: Enhancements
order: 7
---

Scripts can [buy an enhancement](/reference/shops/#enhanceItem) or [equip matching gear](/reference/inventory/#equipByEnhancement) from your inventory.

## Apply an enhancement

Pass the item's name or `{ itemId }` and an [enhancement selector](/reference/#EnhancementSelector). Mira may travel to `/forge` or `/museum` for the shop.

```ts
import { Shops } from "mira";

export default function* () {
  yield* Shops.enhanceItem("Blade", { enhancement: "lucky", special: "spiral carve" });
}
```

## Select an inventory item

Equip the match with the highest enhancement level. Use `slot` to narrow the search. Plain `"forge"` requires a slot.

```ts
import { Inventory } from "mira";

export default function* () {
  yield* Inventory.equipByEnhancement({ slot: "weapon", enhancement: "valiance" });
  yield* Inventory.equipByEnhancement({ slot: "helm", enhancement: "forge" });
}
```

## Supported enhancements

### Basic enhancements

[Basic enhancements](/reference/#BasicEnhancement) work in every slot.

### Weapon specials

Pair an [Awe special](/reference/#AweSpecial) with any basic enhancement except `"spellbreaker"`.

For [Forge weapons](/reference/#ForgeWeaponSpecial), `{ enhancement: "valiance" }` and `{ enhancement: "forge", special: "valiance" }` select the same special. Plain `"forge"` has no special.

These [inventory pairs](/reference/#WeaponPair) also work.

| Enhancement | Special     |
| ----------- | ----------- |
| `wizard`    | `elysium`   |
| `fighter`   | `dauntless` |
| `depths`    | `acheron`   |

### Capes

Use `"forge"` or a [cape name](/reference/#ForgeCape) such as `"lament"`.

### Helms

Use `"forge"`, a [helm name](/reference/#ForgeHelm), or the pair shown in your inventory.

| Name     | Enhancement | Special        |
| -------- | ----------- | -------------- |
| `vim`    | `vim`       | `ether`        |
| `examen` | `examen`    | `ether`        |
| `pneuma` | `pneuma`    | `clairvoyance` |
| `anima`  | `anima`     | `clairvoyance` |
| `hearty` | `grimskull` | `hearty`       |
