---
title: Enhancements
order: 7
---

Scripts can enhance an item from its shop and equip gear by its enhancement. A selector names the enhancement. For Forge and Awe gear, it also names the special.

## Apply an enhancement

Use an enhancement selector with [`Shops.enhanceItem`](/reference/shops/#enhanceItem) to apply the highest level the player can buy. The call opens the shop and joins its map when needed.

```ts
import { Inventory, Shops } from "mira";

export default function* () {
  const applied = yield* Shops.enhanceItem("Blade", { enhancement: "lucky" });
  if (!applied) return;
  yield* Inventory.equipByEnhancement({ enhancement: "lucky", slot: "weapon" });
}
```

## Select an inventory item

A selector has an `enhancement` name and an optional `special` name. For example, use `{ enhancement: "forge", special: "valiance" }`. [`Inventory.equipByEnhancement`](/reference/inventory/#equipByEnhancement) equips the highest-level matching item already in inventory. A bare `forge` selector needs a `slot` or `special` because Forge uses the same enhancement across slots.

## Supported enhancements

`EnhancementSelector` lists every name and every valid pairing, so the editor suggests them and a misspelled name or a special the enhancement can't take is a type error.

### Basic enhancements

`fighter`, `thief`, `hybrid`, `wizard`, `healer`, `spellbreaker`, and `lucky` work in every slot.

### Weapon specials

Pass a Forge special as the `enhancement`, or as the `special` with `enhancement: "forge"`. An Awe special needs a basic enhancement other than `spellbreaker`, such as `{ enhancement: "lucky", special: "spiral carve" }`.

| Name                | Type  |
| ------------------- | ----- |
| `spiral carve`      | Awe   |
| `awe blast`         | Awe   |
| `health vamp`       | Awe   |
| `mana vamp`         | Awe   |
| `powerword die`     | Awe   |
| `lacerate`          | Forge |
| `smite`             | Forge |
| `valiance`          | Forge |
| `arcana's concerto` | Forge |
| `acheron`           | Forge |
| `elysium`           | Forge |
| `praxis`            | Forge |
| `dauntless`         | Forge |
| `ravenous`          | Forge |

Three Forge specials also work with the enhancement that the inventory shows for them: `elysium` with `wizard`, `dauntless` with `fighter`, and `acheron` with `depths`. A bare `forge` selects the Forge enhancement without a special.

### Capes

Pass `forge`, `absolution`, `avarice`, `vainglory`, `penitence`, or `lament` as the `enhancement`. Every name except `forge` also works as the `special` with `enhancement: "forge"`.

### Helms

Pass a helm name as the `enhancement`. Every name except `forge` also works as the `special` with `enhancement: "forge"`. You can also pass the name and special that the inventory shows.

| Name     | Inventory name and special |
| -------- | -------------------------- |
| `forge`  |                            |
| `vim`    | `vim`, `ether`             |
| `examen` | `examen`, `ether`          |
| `pneuma` | `pneuma`, `clairvoyance`   |
| `anima`  | `anima`, `clairvoyance`    |
| `hearty` | `grimskull`, `hearty`      |
