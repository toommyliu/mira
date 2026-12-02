import { Inventory, Shops, type EnhancementSelector, type EnhancementSlot } from "../src/mira.ts";

export const accepted: readonly EnhancementSelector[] = [
  { enhancement: "lucky" },
  { enhancement: "dauntless" },
  { enhancement: "vainglory" },
  { enhancement: "lucky", special: "spiral carve" },
  { enhancement: "forge", special: "valiance" },
  { enhancement: "forge", special: "vim" },
  { enhancement: "fighter", special: "dauntless" },
  { enhancement: "depths", special: "acheron" },
  { enhancement: "grimskull", special: "hearty" },
];

export const calls = [
  Shops.enhanceItem("Blade", { enhancement: "lucky" }),
  Inventory.equipByEnhancement({ enhancement: "forge", slot: "cape" }),
  Inventory.equipByEnhancement({ enhancement: "dauntless" }),
  Inventory.equipByEnhancement({ enhancement: "lucky", slot: "class" }),
  Inventory.equipByEnhancement({ enhancement: "grimskull", special: "hearty", slot: "helm" }),
  // @ts-expect-error a misspelled enhancement
  Shops.enhanceItem("Blade", { enhancement: "lucy" }),
  // @ts-expect-error an alias instead of the name
  Inventory.equipByEnhancement({ enhancement: "dtl" }),
  // @ts-expect-error a weapon special in the helm slot
  Inventory.equipByEnhancement({ enhancement: "dauntless", slot: "helm" }),
  // @ts-expect-error a cape name in the weapon slot
  Inventory.equipByEnhancement({ enhancement: "vainglory", slot: "weapon" }),
  // @ts-expect-error class slots take only basic enhancements
  Inventory.equipByEnhancement({ enhancement: "lucky", special: "spiral carve", slot: "class" }),
  // @ts-expect-error a bare forge needs a slot
  Inventory.equipByEnhancement({ enhancement: "forge" }),
];

export const variables = (
  slot: EnhancementSlot,
  options: { readonly slot?: EnhancementSlot },
  forgeSlot: "weapon" | "helm" | "cape",
  plain: "lucky" | "vim" | "dauntless",
  helm: "forge" | "vim",
  special: "vim" | "dauntless",
) => [
  Inventory.equipByEnhancement({ enhancement: "lucky", slot }),
  Inventory.equipByEnhancement({ enhancement: "lucky", ...options }),
  Inventory.equipByEnhancement({ enhancement: "forge", slot: forgeSlot }),
  Inventory.equipByEnhancement({ enhancement: plain }),
  Inventory.equipByEnhancement({ enhancement: helm, slot: "helm" }),
  Inventory.equipByEnhancement({ enhancement: "forge", special }),
  Shops.enhanceItem("Blade", { enhancement: plain }),
  Shops.enhanceItem("Blade", { enhancement: "forge", special }),
];

// @ts-expect-error spellbreaker has no Awe specials
export const noAwe: EnhancementSelector = { enhancement: "spellbreaker", special: "awe blast" };

// @ts-expect-error a Forge special on a basic enhancement it doesn't belong to
export const luckyDauntless: EnhancementSelector = { enhancement: "lucky", special: "dauntless" };

// @ts-expect-error an Awe special needs a basic enhancement
export const bareAwe: EnhancementSelector = { enhancement: "spiral carve" };

// @ts-expect-error a helm special that isn't this helm's
export const vimClairvoyance: EnhancementSelector = { enhancement: "vim", special: "clairvoyance" };
