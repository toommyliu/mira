package mira.game {
  import mira.Main;

  [BridgeNamespace("shops")]
  public class Shops {
    private static const SHOP_POPUP_LABELS:Object = {
      "Shop": true,
      "MergeShop": true,
      "HouseShop": true
    };

    private static function info():Object {
      return Main.Game.world.shopinfo;
    }

    private static function items():Array {
      var shop:Object = info();
      return shop && shop.items is Array ? shop.items : [];
    }

    private static function find(selector:Object):Object {
      if (!selector || !("shopItemId" in selector)) {
        return ItemLookup.find(items(), selector);
      }

      for each (var item:Object in items()) {
        if (Number(item.ShopItemID) === Number(selector.shopItemId)) {
          return item;
        }
      }

      return null;
    }

    private static function requirements(item:Object):Array {
      var rows:Array = [];
      for each (var need:Object in item.turnin) {
        rows.push({itemId: need.ItemID, name: need.sName, quantity: need.iQty});
      }

      return rows;
    }

    private static function row(item:Object):Object {
      return {
        shopItemId: item.ShopItemID,
        itemId: item.ItemID,
        name: item.sName,
        description: item.sDesc,
        category: item.sType,
        slot: item.sES,
        patternId: item.PatternID,
        procId: item.ItemProcID,
        quantity: item.iQty,
        maxStack: item.iStk,
        cost: item.iCost,
        coins: item.bCoins == 1,
        member: item.bUpg == 1,
        level: item.iLvl,
        faction: item.FactionID > 1 ? {id: item.FactionID, name: item.sFaction, rep: item.iReqRep} : null,
        requirements: requirements(item)
      };
    }

    [BridgeExport]
    public static function getShop():Object {
      var shop:Object = Player.hasAvatar() ? info() : null;
      if (!shop) {
        return null;
      }

      var rows:Array = [];
      for each (var item:Object in items()) {
        rows.push(row(item));
      }

      return {
        id: shop.ShopID,
        name: shop.sName,
        merge: Main.Game.isMergeShop(shop),
        limited: Boolean(shop.bLimited),
        house: shop.bHouse == 1,
        items: rows
      };
    }

    [BridgeExport]
    public static function getItem(selector:Object):Object {
      var item:Object = Player.hasAvatar() ? find(selector) : null;
      return item ? row(item) : null;
    }

    [BridgeExport]
    public static function getMaxBuyQuantity(selector:Object):int {
      var item:Object = Player.hasAvatar() ? find(selector) : null;
      return item ? maximum(item) : 0;
    }

    private static function maximum(item:Object):int {
      var world:Object = Main.Game.world;
      var units:int = world.maximumShopBuys(item);
      // The client multiplies its merge limit by the bundle size, but charges per unit.
      if (item.sES != "ar" && item.iCost > 0 && item.iQty > 1 && item.turnin != null) {
        var data:Object = world.myAvatar.objData;
        units = Math.min(units, Math.floor((item.bCoins == 1 ? data.intCoins : data.intGold) / item.iCost));
      }
      return units;
    }

    [BridgeExport]
    public static function isOpen(shopId:int = 0):Boolean {
      if (!Player.hasAvatar()) {
        return false;
      }
      var popup:Object = Main.Game.ui.mcPopup;
      var shop:Object = info();
      if (!popup || !popup.visible || SHOP_POPUP_LABELS[popup.currentLabel] !== true || !shop) {
        return false;
      }

      return shopId <= 0 || int(shop.ShopID) == shopId;
    }

    [BridgeExport]
    public static function close(shopId:int = 0):Boolean {
      if (!isOpen(shopId)) {
        return false;
      }

      Main.Game.ui.mcPopup.onClose();
      return true;
    }

    [BridgeExport]
    public static function load(shopId:int):void {
      Main.Game.world.sendLoadShopRequest(shopId);
    }

    [BridgeExport]
    public static function loadHairShop(shopId:int):void {
      Main.Game.world.sendLoadHairShopRequest(shopId);
    }

    [BridgeExport]
    public static function openArmorCustomizer():void {
      Main.Game.openArmorCustomize();
    }

    private static function isEnhancement(item:Object):Boolean {
      return String(item.sType).toLowerCase() == "enhancement";
    }

    // Mirrors the refusals in the client's World.sendBuyItemRequest and sendBuyItemRequestWithQuantity, without their message boxes.
    private static function canBuyShopItem(item:Object, quantity:int, needsSpace:Boolean = true):Boolean {
      var game:Object = Main.Game;
      var world:Object = game.world;
      var avatar:Object = world.myAvatar;
      var shop:Object = info();
      var categories:Object = Inventory.categories();
      if (item.bStaff == 1 && avatar.objData.intAccessLevel < 40) {
        return false;
      }
      else if (shop.sField != "" && world.getAchievement(shop.sField, shop.iIndex) != 1) {
        return false;
      }
      else if (item.bUpg == 1 && !avatar.isUpgraded()) {
        return false;
      }
      else if (item.FactionID > 1 && avatar.getRep(item.FactionID) < item.iReqRep) {
        return false;
      }
      else if (!validateArmor(item)) {
        return false;
      }
      else if (item.iQSindex >= 0 && world.getQuestValue(item.iQSindex) < int(item.iQSvalue)) {
        return false;
      }
      else if (categories.isToken(item) && categories.tokenHave(item, world) < categories.tokenNeed(item, quantity)) {
        return false;
      }
      else if (
          (avatar.isItemInInventory(item.ItemID) || avatar.isItemInBank(item.ItemID)) &&
          avatar.isItemStackMaxed(item.ItemID)
        ) {
        return false;
      }
      else if (item.bCoins == 0 && item.iCost > avatar.objData.intGold) {
        return false;
      }
      else if (item.bCoins == 1 && item.iCost > avatar.objData.intCoins) {
        return false;
      }
      else if (!needsSpace) {
        return true;
      }
      else if (game.isHouseItem(item)) {
        return avatar.houseitems.length < avatar.objData.iHouseSlots;
      }

      return !categories.isFullFor(
        avatar.items,
        item,
        avatar.objData.iBagSlots,
        categories.freedBy(avatar.items, item, quantity)
      );
    }

    private static function validateArmor(item:Object):Boolean {
      var avatar:Object = Main.Game.world.myAvatar;
      var required:int = int(item.iReqCP);
      var classIds:Array;
      switch (int(item.ItemID)) {
        case 319:
        case 2083:
          // Only the last group determines the result of Game.validateArmor.
          classIds = [20, 15651, 409];
          required = 302500;
          break;
        case 409:
          classIds = [20, 15651];
          break;
        case 408:
          classIds = [17, 15653];
          break;
        case 410:
          classIds = [18, 15652];
          break;
        case 407:
          classIds = [16, 15654];
          break;
        default:
          return !(Number(item.iClass) > 0 && avatar.getCPByID(item.iClass) < item.iReqCP);
      }

      for each (var id:int in classIds) {
        if (avatar.getCPByID(id) >= required) {
          return true;
        }
      }
      return false;
    }

    private static function purchaseUnits(item:Object, quantity:int):int {
      if (!item || quantity <= 0) {
        return 0;
      }
      var bundle:int = Math.max(1, int(item.iQty));
      var units:int = quantity == 1 ? bundle : quantity;
      if (units % bundle != 0 ||
          (info().bLimited == 1 && item.iQtyRemain != null && item.iQtyRemain >= 0 && item.iQtyRemain < units)) {
        return 0;
      }
      return canBuyShopItem(item, units) && maximum(item) >= units ? units : 0;
    }

    [BridgeExport]
    public static function canBuyItem(selector:Object, quantity:int = 1):Boolean {
      return Player.hasAvatar() && purchaseUnits(find(selector), quantity) > 0;
    }

    [BridgeExport]
    public static function buy(selector:Object, quantity:int = 1):Boolean {
      var item:Object = Player.hasAvatar() ? find(selector) : null;
      var units:int = purchaseUnits(item, quantity);
      var world:Object = Main.Game.world;
      if (!units || !world.coolDown("buyItem")) {
        return false;
      }

      var args:Array = [item.ItemID, info().ShopID, item.ShopItemID];
      if (units != 1) {
        args.push(units);
      }

      world.shopBuyItem = item;
      Main.Game.sfc.sendXtMessage("zm", "buyItem", args, "str", world.curRoom);
      return true;
    }

    // Applying an enhancement adds nothing to the bag, so bag space never blocks it.
    [BridgeExport]
    public static function canEnhance(selector:Object):Boolean {
      var enhancement:Object = find(selector);
      return enhancement != null && isEnhancement(enhancement) &&
        int(enhancement.iLvl) <= int(Main.Game.world.myAvatar.objData.intLevel) &&
        canBuyShopItem(enhancement, 1, false);
    }

    // Mirrors the refusals in the client's World.sendEnhItemRequestShop, without its message box and confirmation.
    [BridgeExport]
    public static function enhance(selector:Object, itemId:int):Boolean {
      var enhancement:Object = find(selector);
      var world:Object = Main.Game.world;
      if (!enhancement || !isEnhancement(enhancement) || !Inventory.find({itemId: itemId})) {
        return false;
      }

      if (world.myAvatar.objData.intGold < enhancement.iCost || !world.coolDown("buyItem")) {
        return false;
      }

      world.enhItem = [itemId];
      world.confirmSendEnhItemRequestShop({accept: true, enh: enhancement, item: [itemId]});
      return true;
    }

    internal static function favorite(id:int):Boolean {
      var favorites:Object = Main.getInstance().getGameDomain().getDefinition("liteAssets.draw.FavStore");
      return favorites.has(id);
    }

    private static function canSell(item:Object, quantity:int):Boolean {
      var placed:Boolean = item.sType == "Floor Item" || item.sType == "Wall Item";
      if (quantity <= 0 || quantity > int(item.iQty) || favorite(item.ItemID)) {
        return false;
      }

      if ((item.bEquip == 1 && !placed) || int(item.bEquip) >= int(item.iQty)) {
        return false;
      }

      var bought:Boolean = item.iHrs != null || item.tPurchase != null;
      if (item.bCoins == 1 && !bought && item.iCost != 0) {
        return false;
      }

      return !(item.hasOwnProperty("sMeta") && String(item.sMeta).indexOf("NoSell") > -1);
    }

    [BridgeExport]
    public static function sell(selector:Object, quantity:int = -1):Boolean {
      var item:Object = Inventory.find(selector);
      var world:Object = Main.Game.world;
      if (!item) {
        return false;
      }

      var amount:int = quantity == -1 ? int(item.iQty) : quantity;
      if (!canSell(item, amount) || !world.coolDown("sellItem")) {
        return false;
      }

      Main.Game.sfc.sendXtMessage("zm", "sellItem", [item.ItemID, amount, item.CharItemID], "str", world.curRoom);
      return true;
    }
  }
}
