package mira.game {
  import mira.Main;
  import mira.generated.EquipmentSlot;

  [BridgeNamespace("inventory")]
  public class Inventory {
    private static const SERVER_USE:String = "serveruse";
    private static const UNEQUIPPABLE_SLOTS:Array = [EquipmentSlot.WEAPON, EquipmentSlot.CLASS];
    private static const UNENHANCED_SLOTS:Array = [EquipmentSlot.MISC, EquipmentSlot.ARMOR, EquipmentSlot.PET, EquipmentSlot.AMULET];

    [BridgeIgnore]
    public static function categories():Object {
      return Class(Main.getInstance().getGameDomain().getDefinition("InvCat"));
    }

    [BridgeIgnore]
    public static function row(item:Object):Object {
      var result:Object = {
        itemId: item.ItemID,
        charItemId: item.CharItemID,
        name: item.sName,
        description: item.sDesc,
        quantity: ItemLookup.quantity(item),
        maxStack: item.iStk,
        category: item.sType,
        slot: item.sES,
        link: item.sLink,
        meta: item.sMeta,
        boosts: GearBoosts.parse(item.sMeta),
        file: item.sFile,
        equipped: item.bEquip == 1,
        wearable: item.hasOwnProperty("bWear"),
        worn: item.bWear == 1,
        member: item.bUpg == 1,
        coins: item.bCoins == 1,
        pool: categories().poolOf(item),
        classRank: null,
        enhId: item.EnhID,
        enhLevel: item.EnhLvl,
        enhPatternId: item.EnhPatternID,
        enhProcId: item.ProcID,
        enhDps: item.EnhDPS,
        enhRange: item.EnhRng,
        enhRarity: item.EnhRty
      };
      if (item.sType == "Class") {
        result.classPoints = int(item.iQty);
        result.classRank = Main.Game.getRankFromPoints(result.classPoints);
      }
      return result;
    }

    [BridgeIgnore]
    public static function find(selector:Object):Object {
      return ItemLookup.find(Main.Game.world.myAvatar.items, selector);
    }

    [BridgeExport]
    public static function getItems():Array {
      var rows:Array = [];
      var me:Object = Player.avatar();
      if (!me) {
        return rows;
      }
      for each (var item:Object in me.items) {
        rows.push(row(item));
      }

      return rows;
    }

    // Match the integer fields accepted by the inventory row decoder.
    private static function whole(value:*):int {
      return value is Number && value == int(value) ? int(value) : 0;
    }

    [BridgeExport]
    public static function bestEnhancedItem(wanted:Object):int {
      var me:Object = Player.avatar();
      if (!me) {
        return 0;
      }
      var bestId:int = 0;
      var bestLevel:int = 0;
      for each (var item:Object in me.items) {
        if (!(item.sES is String) || !wanted.hasOwnProperty(item.sES)) {
          continue;
        }
        var kind:Object = wanted[item.sES];
        if (!ItemLookup.validItem(item) || whole(item.EnhID) <= 0 ||
            whole(item.EnhPatternID) != kind.patternId || Math.max(0, whole(item.ProcID)) != kind.procId) {
          continue;
        }
        var level:int = whole(item.EnhLvl);
        if (!bestId || level > bestLevel) {
          bestId = item.ItemID;
          bestLevel = level;
        }
      }
      return bestId;
    }

    [BridgeIgnore]
    public static function boostCandidates(items:Array):Array {
      var rows:Array = [];
      for each (var item:Object in items) {
        var category:String = item.sType as String;
        if (!category || category.length != SERVER_USE.length || category.toLowerCase() != SERVER_USE) {
          continue;
        }

        rows.push({
          itemId: item.ItemID,
          name: item.sName,
          quantity: item.iQty,
          category: category,
          link: item.sLink
        });
      }

      return rows;
    }

    [BridgeExport]
    public static function getBoostCandidates():Array {
      return boostCandidates(Main.Game.world.myAvatar.items);
    }

    [BridgeExport]
    public static function getQuantity(selector:Object):int {
      return ItemLookup.checkedQuantity(Player.hasAvatar() ? find(selector) : null);
    }

    [BridgeExport]
    public static function getItem(selector:Object):Object {
      var item:Object = Player.hasAvatar() ? find(selector) : null;
      return item ? row(item) : null;
    }

    [BridgeExport]
    public static function hasItem(selector:Object):Boolean {
      return Player.hasAvatar() && ItemLookup.validItem(find(selector));
    }

    [BridgeExport]
    public static function isEquipped(selector:Object):Boolean {
      var item:Object = Player.hasAvatar() ? find(selector) : null;
      return ItemLookup.validItem(item) && item.bEquip == 1;
    }

    internal static function getSlots():int {
      return Main.Game.world.myAvatar.objData.iBagSlots;
    }

    internal static function getUsedSlots(pool:String):int {
      var items:Array = Main.Game.world.myAvatar.items;
      return pool == "misc" ? categories().countMisc(items) : categories().countBag(items);
    }

    [BridgeExport("getSlots")]
    public static function slots():int {
      return Player.hasAvatar() ? getSlots() : 0;
    }

    [BridgeExport("getUsedSlots")]
    public static function usedSlots(pool:String):int {
      return Player.hasAvatar() ? getUsedSlots(pool) : 0;
    }

    [BridgeExport]
    public static function getAvailableSlots(pool:String):int {
      return Player.hasAvatar() ? Math.max(0, getSlots() - getUsedSlots(pool)) : 0;
    }

    private static function isUsable(item:Object):Boolean {
      return item.sType == "Item";
    }

    private static function canChangeEquipment():Boolean {
      var world:Object = Main.Game.world;
      var leaf:Object = world.getUoLeafById(world.myAvatar.uid);
      return leaf != null && leaf.intState == 1 && !world.bPvP;
    }

    // Mirrors the refusals in the client's Game.toggleItemEquip, without its message boxes.
    [BridgeExport]
    public static function equip(selector:Object):Boolean {
      var item:Object = find(selector);
      var world:Object = Main.Game.world;
      if (!item || (item.bEquip == 1 && !isUsable(item)) || !canChangeEquipment()) {
        return false;
      }

      if ((item.bUpg == 1 && !world.myAvatar.isUpgraded()) || int(item.EnhLvl) > int(world.myAvatar.objData.intLevel)) {
        return false;
      }

      if (isUsable(item)) {
        world.equipUseableItem(item);
        return true;
      }

      if (UNENHANCED_SLOTS.indexOf(item.sES) == -1 && item.EnhID <= 0) {
        return false;
      }

      return world.sendEquipItemRequest(item);
    }

    [BridgeExport]
    public static function unequip(selector:Object):Boolean {
      var item:Object = find(selector);
      var world:Object = Main.Game.world;
      if (!item || item.bEquip != 1 || !canChangeEquipment() || UNEQUIPPABLE_SLOTS.indexOf(item.sES) != -1) {
        return false;
      }

      if (isUsable(item)) {
        world.unequipUseableItem(item);
        return true;
      }

      if (!world.coolDown("unequipItem")) {
        return false;
      }

      Main.Game.sfc.sendXtMessage("zm", "unequipItem", [item.ItemID], "str", world.curRoom);
      return true;
    }

    [BridgeExport("use")]
    public static function useItem(selector:Object):Boolean {
      var item:Object = find(selector);
      if (!item) {
        return false;
      }

      var link:String = String(item.sLink).toLowerCase();
      if (String(item.sType).toLowerCase() != SERVER_USE && link != "elixir" && link != "tonic") {
        return false;
      }

      Main.Game.world.sendUseItemRequest(item);
      return true;
    }

    [BridgeExport]
    public static function wear(selector:Object):Boolean {
      var item:Object = find(selector);
      var world:Object = Main.Game.world;
      if (!item || !item.hasOwnProperty("bWear") || item.bWear == 1) {
        return false;
      }

      if ((item.bUpg == 1 && !world.myAvatar.isUpgraded()) || !world.coolDown("wearItem")) {
        return false;
      }

      Main.Game.sfc.sendXtMessage("zm", "wearItem", [item.ItemID], "str", world.curRoom);
      return true;
    }
  }
}
