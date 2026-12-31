package mira.game {
  import mira.Main;

  [BridgeNamespace("skua")]
  public class SkuaItems {
    private static function get categorized():Boolean {
      return Main.getInstance().getGameDomain().hasDefinition("InvCat");
    }

    [BridgeExport]
    public static function hasInventoryCategories():String {
      return String(categorized);
    }

    [BridgeExport]
    public static function inventoryBagUsedSlots():int {
      return categorized ? Inventory.getUsedSlots("bag") : Main.Game.world.myAvatar.items.length;
    }

    [BridgeExport]
    public static function inventoryMiscSlots():int {
      if (!categorized) {
        return 0;
      }
      var pools:Object = Inventory.categories();
      return "MISC_SLOTS" in pools ? pools.MISC_SLOTS : Inventory.getSlots();
    }

    [BridgeExport]
    public static function inventoryMiscUsedSlots():int {
      return categorized ? Inventory.getUsedSlots("misc") : 0;
    }

    [BridgeExport]
    public static function freeSlots(kind:String):int {
      switch (kind) {
        case "bag": return Inventory.slots() - inventoryBagUsedSlots();
        case "misc": return inventoryMiscSlots() - inventoryMiscUsedSlots();
        case "bank": return Bank.getSlots() - Bank.getUsedSlots();
        case "house":
          var me:Object = Player.avatar();
          return House.getSlots() - (me && me.houseitems ? House.getUsedSlots() : 0);
      }
      return 0;
    }

    [BridgeExport]
    public static function isFavoriteItem(itemID:int):String {
      return String(Main.getInstance().getGameDomain().hasDefinition("liteAssets.draw.FavStore") && Shops.favorite(itemID));
    }

    [BridgeExport]
    public static function inventoryPool(itemJson:String):String {
      return categorized ? Inventory.categories().poolOf(JSON.parse(itemJson)) : "bag";
    }

    [BridgeExport]
    public static function inventoryHasSpaceFor(itemJson:String, quantity:int = 1, purchase:Boolean = false, outgoingJson:String = null):String {
      var item:Object = JSON.parse(itemJson);
      var me:Object = Main.Game.world.myAvatar;
      if (!categorized) {
        if (outgoingJson != null || me.items.length < Inventory.getSlots()) {
          return "true";
        }
        var owned:Object = ItemLookup.find(me.items, {itemId: int(item.ItemID)});
        return String(owned != null && int(owned.iQty) < int(owned.iStk));
      }
      var pools:Object = Inventory.categories();
      if (pools.isHouse(item)) {
        return String(me.houseitems.length < me.objData.iHouseSlots);
      }
      var freed:int = purchase ? pools.freedBy(me.items, item, quantity) : 0;
      if (outgoingJson != null && pools.poolOf(JSON.parse(outgoingJson)) == pools.poolOf(item)) {
        ++freed;
      }
      return String(!pools.isFullFor(me.items, item, Inventory.getSlots(), freed));
    }

    private static function getShopItemByID(itemID:int, shopItemID:int):* {
      for each (var item:Object in Main.Game.world.shopinfo.items) {
        if (item && item.ItemID == itemID && (shopItemID == -1 || item.ShopItemID == shopItemID)) {
          return item;
        }
      }
      return null;
    }

    [BridgeExport]
    public static function getUnmetPurchaseRequirements(itemID:int, shopItemID:int, quantity:int = -1):String {
      var item:Object = getShopItemByID(itemID, shopItemID);
      if (!item) {
        return JSON.stringify(["Item is not in the loaded shop."]);
      }
      if (quantity != -1 && quantity <= 0) {
        return JSON.stringify(["Purchase quantity must be positive."]);
      }

      var world:Object = Main.Game.world;
      var missing:Array = [];
      if (item.iQSindex != null && item.iQSindex >= 0 && world.getQuestValue(item.iQSindex) < item.iQSvalue) {
        missing.push("Quest requirement not met.");
      }

      var costs:Object = {};
      for each (var part:Object in item.turnin) {
        addCost(costs, part.ItemID, part.iQty, part.sName);
      }
      addCost(costs, item.TokID, item.TokQty, item.TokName);

      var batches:int = Math.max(1, Math.floor(quantity / Math.max(1, int(item.iQty))));
      for (var id:String in costs) {
        var owned:Object = world.invTree[id];
        var cost:Object = costs[id];
        var shortage:int = cost.count * batches - (owned ? int(owned.iQty) : 0);
        if (shortage > 0) {
          var name:String = cost.name || (owned && owned.sName) || ("Item #" + id);
          missing.push("Missing " + shortage + " x " + name + " in inventory.");
        }
      }
      return JSON.stringify(missing);
    }

    private static function addCost(costs:Object, id:int, count:int, name:String):void {
      if (id <= 0 || count <= 0) {
        return;
      }
      var cost:Object = costs[id];
      if (!cost) {
        costs[id] = {name: name, count: count};
      } else {
        cost.count += count;
        if (name) {
          cost.name = name;
        }
      }
    }

    private static const PADDING:RegExp = /^[\s\u0085]+|[\s\u0085]+$/g;
    // Enum.TryParse also accepts padded names, numbers and comma-separated names.
    private static const CLASS_CANDIDATE:RegExp = /class|[0-9,]/i;

    [BridgeExport]
    public static function currentClassCandidates():String {
      var state:* = Player.getAvatarState();
      if (state != 1 && state != 2) {
        return null;
      }

      var candidates:Array = [];
      for each (var item:Object in Main.Game.world.myAvatar.items as Array) {
        if (!item || typeof item != "object" || item.bEquip == 0) {
          continue;
        }
        var equipped:String = String(item.bEquip);
        if (equipped != "1" && equipped.toLowerCase() != "true") {
          continue;
        }
        var category:String = String(item.sType);
        if (CLASS_CANDIDATE.test(category)) {
          candidates.push(item);
          if (category.toLowerCase() == "class") {
            break;
          }
        }
      }
      return candidates.length ? JSON.stringify(candidates) : null;
    }

    private static function named(item:Object, wanted:String):Boolean {
      if (!item || typeof item != "object" || !(item.sName is String)) {
        return false;
      }
      var label:String = item.sName.toLowerCase();
      return label.indexOf(wanted) >= 0 && label.replace(PADDING, "") == wanted;
    }

    [BridgeExport]
    public static function hasItem(name:String, quantity:int, temporary:Boolean):Boolean {
      var game:Object = Main.Game;
      var avatar:Object = game && game.world ? game.world.myAvatar : null;
      var bag:String = temporary ? "tempitems" : "items";
      var wanted:String = name.toLowerCase();
      for each (var item:Object in avatar ? avatar[bag] : null) {
        if (!named(item, wanted)) {
          continue;
        }
        if (int(item.iQty) >= quantity || String(item.sType).toLowerCase().replace(PADDING, "") == "class") {
          return true;
        }
      }
      return false;
    }

    [BridgeExport]
    public static function houseItemStacks(name:String):String {
      var avatar:Object = Player.avatar();
      var wanted:String = name.toLowerCase();
      var stacks:Array = [];
      for each (var item:Object in avatar ? avatar.houseitems : null) {
        if (named(item, wanted)) {
          stacks.push({iQty: item.iQty, sType: item.sType});
        }
      }
      return JSON.stringify(stacks);
    }

    [BridgeExport]
    public static function findItemsByName(path:String, name:String):String {
      var wanted:String = name.toLowerCase();
      var found:Array = [];
      for each (var item:Object in itemsAt(path)) {
        var label:String = String(item.sName);
        if (label.length >= wanted.length && label.toLowerCase().indexOf(wanted) >= 0) {
          found.push(item);
        }
      }
      return JSON.stringify(found);
    }

    [BridgeExport]
    public static function findItemsById(path:String, itemId:int):String {
      return JSON.stringify(itemsById(path, itemId));
    }

    [BridgeExport]
    public static function findAddedItem(itemId:int):String {
      var items:Array = itemsById("world.myAvatar.items", itemId);
      if (items.length) {
        return JSON.stringify({inventory: items});
      }
      items = itemsById("world.myAvatar.tempitems", itemId);
      if (items.length) {
        return JSON.stringify({temporary: items});
      }
      return JSON.stringify({bank: itemsById("world.bankinfo.items", itemId)});
    }

    private static function itemsById(path:String, itemId:int):Array {
      var found:Array = [];
      for each (var item:Object in itemsAt(path)) {
        if (int(item.ItemID) == itemId) {
          found.push(item);
        }
      }
      return found;
    }

    private static function itemsAt(path:String):Array {
      return Main.resolvePath(Main.Game, path.split("."), true) as Array;
    }
  }
}
