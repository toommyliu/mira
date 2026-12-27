//! AQW equipment codes are also keys in costumes and saved outfits.
//! Preserve unfamiliar codes when comparing two items or exposing raw rows.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EquipmentSlot<'a>(pub &'a str);

impl<'a> EquipmentSlot<'a> {
    pub const WEAPON: Self = Self("Weapon");
    pub const CLASS: Self = Self("ar");
    pub const CAPE: Self = Self("ba");
    pub const ARMOR: Self = Self("co");
    pub const HELM: Self = Self("he");
    pub const MISC: Self = Self("mi");
    pub const PET: Self = Self("pe");
    pub const AMULET: Self = Self("am");
    pub const NONE: Self = Self("None");

    pub const OUTFIT: [Self; 9] = [
        Self::WEAPON,
        Self::CLASS,
        Self::CAPE,
        Self::ARMOR,
        Self::HELM,
        Self::MISC,
        Self::PET,
        Self::AMULET,
        Self::NONE,
    ];

    pub fn needs_enhancement(self) -> bool {
        !matches!(self, Self::MISC | Self::ARMOR | Self::PET | Self::AMULET)
    }

    pub fn can_unequip(self) -> bool {
        !matches!(self, Self::WEAPON | Self::CLASS)
    }

    pub fn is_costume(self) -> bool {
        matches!(self, Self::WEAPON | Self::HELM | Self::CAPE | Self::ARMOR)
    }
}
